//! Fully linked numeric passives. Class and item ownership are checked before
//! a rule is applied. Percentages here are fractions, not display points.
use crate::items::DerivedStats;
use crate::skills::HeroClass;

/// 70-level `PowerFormulaTables` `"Healing"` curve (`index = level - 1`, levels `1..=70`).
pub type HealingCurve = [f32; 70];

pub fn healing_at(curve: &HealingCurve, level: u32) -> f32 {
    curve[(level.clamp(1, 70) - 1) as usize]
}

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
    SlowedOrColdTarget,
    HatredSpenderSlow,
    HitMoveSpeed,
    LightningStun,
    ArcaneSlow,
    PoisonWeaken,
    DamageWeaken,
    ArcaneReserve,
    GlassCannon,
    PierceTheVeil,
    ManaAttunement,
    Perfectionist,
    SteadyAim,
    Animosity,
    FireConflagration,
    StandAlone,
    Harmony,
    JungleFortitude,
    HoldYourGround,
    HolyCause,
    BloodRitual,
    GalvanizingWard,
    SpiritGenSpeed,
    SignatureArcanePower,
    SpiritManaReturn,
    MantraResonance,
    BloodIsPower,
    GrislyTribute,
    RigorMortis,
    SkillGroupAttackSpeed,
    SkillGroupDamage,
    SkillGroupDamageAndCooldown,
    DistantSkillDamage,
    SkillCastResource,
    SkillHitManaRegen,
    SkillGroupCooldown,
    SkillCostAndCooldown,
    SkillHitRoot,
    SkillCastMoveSpeed,
    ResourceSpentHeal,
    VigilantRegen,
    BlockHeal,
    LeechLifeOnHit,
    HighResourceDamage,
    LowHealthFuryGuard,
    PetHealthAndCap,
    PetDamageAndCap,
    SkillOrChillWeaken,
    SignatureEmpower,
    ElementalExposure,
    SkillCastInvuln,
    CheatDeathNearDeath,
    CheatDeathNervesOfSteel,
    CheatDeathSpiritVessel,
    CheatDeathAwareness,
    CheatDeathShieldShock,
    CheatDeathFinalService,
    CheatDeathIndestructible,
    HealthyHitAttackSpeed,
    NearbyDeathRestore,
    KillPrimaryStack,
    MoveDistanceDamage,
    NearbyEnemyDamageCap,
    StillRegenStacks,
    StillArmorResistDamage,
    GlobeRegenSpeedStacks,
    GlobeManaIntStacks,
    TripleSkillGroupBonus,
}

impl Kind {
    pub const ALL: [Self; 88] = [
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
        Self::SlowedOrColdTarget,
        Self::HatredSpenderSlow,
        Self::HitMoveSpeed,
        Self::LightningStun,
        Self::ArcaneSlow,
        Self::PoisonWeaken,
        Self::DamageWeaken,
        Self::ArcaneReserve,
        Self::GlassCannon,
        Self::PierceTheVeil,
        Self::ManaAttunement,
        Self::Perfectionist,
        Self::SteadyAim,
        Self::Animosity,
        Self::FireConflagration,
        Self::StandAlone,
        Self::Harmony,
        Self::JungleFortitude,
        Self::HoldYourGround,
        Self::HolyCause,
        Self::BloodRitual,
        Self::GalvanizingWard,
        Self::SpiritGenSpeed,
        Self::SignatureArcanePower,
        Self::SpiritManaReturn,
        Self::MantraResonance,
        Self::BloodIsPower,
        Self::GrislyTribute,
        Self::RigorMortis,
        Self::SkillGroupAttackSpeed,
        Self::SkillGroupDamage,
        Self::SkillGroupDamageAndCooldown,
        Self::DistantSkillDamage,
        Self::SkillCastResource,
        Self::SkillHitManaRegen,
        Self::SkillGroupCooldown,
        Self::SkillCostAndCooldown,
        Self::SkillHitRoot,
        Self::SkillCastMoveSpeed,
        Self::ResourceSpentHeal,
        Self::VigilantRegen,
        Self::BlockHeal,
        Self::LeechLifeOnHit,
        Self::HighResourceDamage,
        Self::LowHealthFuryGuard,
        Self::PetHealthAndCap,
        Self::PetDamageAndCap,
        Self::SkillOrChillWeaken,
        Self::SignatureEmpower,
        Self::ElementalExposure,
        Self::SkillCastInvuln,
        Self::CheatDeathNearDeath,
        Self::CheatDeathNervesOfSteel,
        Self::CheatDeathSpiritVessel,
        Self::CheatDeathAwareness,
        Self::CheatDeathShieldShock,
        Self::CheatDeathFinalService,
        Self::CheatDeathIndestructible,
        Self::HealthyHitAttackSpeed,
        Self::NearbyDeathRestore,
        Self::KillPrimaryStack,
        Self::MoveDistanceDamage,
        Self::NearbyEnemyDamageCap,
        Self::StillRegenStacks,
        Self::StillArmorResistDamage,
        Self::GlobeRegenSpeedStacks,
        Self::GlobeManaIntStacks,
        Self::TripleSkillGroupBonus,
    ];

    /// Whether this rule multiplies a coefficient by the `PowerFormulaTables` `"Healing"` curve.
    pub const fn needs_healing_curve(self) -> bool {
        matches!(
            self,
            Self::ResourceSpentHeal
                | Self::VigilantRegen
                | Self::BlockHeal
                | Self::LeechLifeOnHit
                | Self::CheatDeathIndestructible
        )
    }

    /// Whether this rule requires companion extra parameters in `PSKE`.
    pub const fn needs_extra(self) -> bool {
        matches!(
            self,
            Self::CheatDeathNearDeath
                | Self::CheatDeathNervesOfSteel
                | Self::CheatDeathSpiritVessel
                | Self::CheatDeathAwareness
                | Self::CheatDeathShieldShock
                | Self::CheatDeathFinalService
                | Self::CheatDeathIndestructible
                | Self::HealthyHitAttackSpeed
                | Self::NearbyDeathRestore
                | Self::KillPrimaryStack
                | Self::MoveDistanceDamage
                | Self::NearbyEnemyDamageCap
                | Self::StillRegenStacks
                | Self::StillArmorResistDamage
                | Self::GlobeRegenSpeedStacks
                | Self::GlobeManaIntStacks
                | Self::TripleSkillGroupBonus
        )
    }

    /// Number of distinct target skill groups required in `PSKT` (`0` = untargeted).
    pub const fn required_groups(self) -> u8 {
        match self {
            Self::TripleSkillGroupBonus => 3,
            Self::SkillGroupDamageAndCooldown
            | Self::SkillCostAndCooldown
            | Self::PetHealthAndCap
            | Self::PetDamageAndCap => 2,
            Self::SkillGroupAttackSpeed
            | Self::SkillGroupDamage
            | Self::DistantSkillDamage
            | Self::SkillCastResource
            | Self::SkillHitManaRegen
            | Self::SkillGroupCooldown
            | Self::SkillHitRoot
            | Self::SkillCastMoveSpeed
            | Self::SkillOrChillWeaken
            | Self::SkillCastInvuln => 1,
            _ => 0,
        }
    }

    pub const fn needs_targets(self) -> bool {
        self.required_groups() > 0
    }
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
            Kind::SlowedOrColdTarget => class == HeroClass::DemonHunter && v <= 1. && s == 0.,
            Kind::HatredSpenderSlow => {
                class == HeroClass::DemonHunter && v < 1. && s > 0. && s <= 30.
            }
            Kind::HitMoveSpeed => class == HeroClass::DemonHunter && v <= 1. && s > 0. && s <= 30.,
            Kind::LightningStun => class == HeroClass::Wizard && v <= 1. && s > 0. && s <= 10.,
            Kind::ArcaneSlow => class == HeroClass::Wizard && v < 1. && s > 0. && s <= 30.,
            Kind::PoisonWeaken => class == HeroClass::WitchDoctor && v < 1. && s > 0. && s <= 30.,
            Kind::DamageWeaken => class == HeroClass::Monk && v < 1. && s > 0. && s <= 30.,
            Kind::ArcaneReserve => class == HeroClass::Wizard && v <= 500. && s > 0. && s <= 100.,
            Kind::GlassCannon => class == HeroClass::Wizard && v <= 5. && s > 0. && s < 1.,
            Kind::PierceTheVeil => class == HeroClass::WitchDoctor && v <= 5. && s > 0. && s <= 5.,
            Kind::ManaAttunement => class == HeroClass::WitchDoctor && v <= 5. && s > 0. && s < 1.,
            Kind::Perfectionist => class == HeroClass::DemonHunter && v < 1. && s > 0. && s <= 5.,
            Kind::SteadyAim => class == HeroClass::DemonHunter && v <= 5. && s > 0. && s <= 200.,
            Kind::Animosity => class == HeroClass::Barbarian && v <= 5. && s > 0. && s <= 500.,
            Kind::FireConflagration => class == HeroClass::Wizard && v <= 1. && s > 0. && s <= 30.,
            Kind::StandAlone => class == HeroClass::Necromancer && v <= 5. && s > 0. && s <= 1.,
            Kind::Harmony => class == HeroClass::Monk && v <= 1. && s == 0.,
            Kind::JungleFortitude => class == HeroClass::WitchDoctor && v < 1. && s == 0.,
            Kind::HoldYourGround => class == HeroClass::Crusader && v < 1. && s == 0.,
            Kind::HolyCause => class == HeroClass::Crusader && v <= 5. && s > 0. && s < 1.,
            Kind::BloodRitual => class == HeroClass::WitchDoctor && v < 1. && s > 0. && s < 1.,
            Kind::GalvanizingWard => class == HeroClass::Wizard && v <= 5. && s > 0. && s <= 60.,
            Kind::SpiritGenSpeed => class == HeroClass::Monk && v <= 5. && s == 0.,
            Kind::SignatureArcanePower => class == HeroClass::Wizard && v <= 100. && s == 0.,
            Kind::SpiritManaReturn => {
                class == HeroClass::WitchDoctor && v <= 1000. && s > 0. && s <= 60.
            }
            Kind::MantraResonance => class == HeroClass::Monk && v < 1. && s > 0. && s <= 100.,
            Kind::BloodIsPower => class == HeroClass::Necromancer && v <= 5. && s > 0. && s < 1.,
            Kind::GrislyTribute => class == HeroClass::Necromancer && v <= 5. && s == 0.,
            Kind::RigorMortis => class == HeroClass::Necromancer && v < 1. && s > 0. && s <= 30.,
            Kind::SkillGroupAttackSpeed => {
                matches!(class, HeroClass::Crusader | HeroClass::Necromancer) && v <= 5. && s == 0.
            }
            Kind::SkillGroupDamage => class == HeroClass::Crusader && v <= 5. && s == 0.,
            Kind::SkillGroupDamageAndCooldown => {
                class == HeroClass::Crusader && v <= 5. && s > 0. && s < 1.
            }
            Kind::DistantSkillDamage => {
                class == HeroClass::Barbarian && v <= 5. && s > 0. && s <= 200.
            }
            Kind::SkillCastResource => class == HeroClass::Barbarian && v <= 200. && s == 0.,
            Kind::SkillHitManaRegen => {
                class == HeroClass::WitchDoctor && v <= 5. && s > 0. && s <= 60.
            }
            Kind::SkillGroupCooldown => class == HeroClass::WitchDoctor && v < 1. && s == 0.,
            Kind::SkillCostAndCooldown => class == HeroClass::Necromancer && v < 1. && s == 0.,
            Kind::SkillHitRoot => class == HeroClass::Necromancer && v <= 1. && s > 0. && s <= 30.,
            Kind::SkillCastMoveSpeed => {
                class == HeroClass::DemonHunter && v <= 2. && s > 0. && s <= 30.
            }
            Kind::ResourceSpentHeal => {
                matches!(
                    class,
                    HeroClass::Barbarian | HeroClass::Monk | HeroClass::Crusader
                ) && v <= 1.
                    && s > 0.
                    && s <= 1.
            }
            Kind::VigilantRegen => class == HeroClass::Crusader && v <= 1. && s > 0. && s < 1.,
            Kind::BlockHeal => class == HeroClass::Crusader && v <= 1. && s == 0.,
            Kind::LeechLifeOnHit => class == HeroClass::DemonHunter && v <= 1. && s > 0. && s <= 5.,
            Kind::HighResourceDamage => {
                class == HeroClass::Barbarian && v <= 5. && s > 0. && s <= 1.
            }
            Kind::LowHealthFuryGuard => class == HeroClass::Barbarian && v < 1. && s > 0. && s < 1.,
            Kind::PetHealthAndCap => {
                class == HeroClass::WitchDoctor && v <= 5. && (1. ..=10.).contains(&s)
            }
            Kind::PetDamageAndCap => {
                class == HeroClass::WitchDoctor && v <= 5. && (1. ..=10.).contains(&s)
            }
            Kind::SkillOrChillWeaken => {
                class == HeroClass::DemonHunter && v < 1. && s > 0. && s <= 30.
            }
            Kind::SignatureEmpower => {
                class == HeroClass::Wizard && v <= 5. && (1. ..=20.).contains(&s)
            }
            Kind::ElementalExposure => class == HeroClass::Wizard && v <= 1. && s > 0. && s <= 30.,
            Kind::SkillCastInvuln => {
                class == HeroClass::Necromancer && v <= 30. && s > 0. && s <= 300.
            }
            Kind::CheatDeathNearDeath => class == HeroClass::Monk && v <= 1. && s > 0. && s <= 30.,
            Kind::CheatDeathNervesOfSteel => {
                class == HeroClass::Barbarian && v < 1. && s > 0. && s < 1.
            }
            Kind::CheatDeathSpiritVessel => {
                class == HeroClass::WitchDoctor && v <= 1. && s > 0. && s <= 30.
            }
            Kind::CheatDeathAwareness => {
                class == HeroClass::DemonHunter && v <= 1. && s > 0. && s <= 30.
            }
            Kind::CheatDeathShieldShock => {
                class == HeroClass::Wizard && v <= 10. && s > 0. && s <= 30.
            }
            Kind::CheatDeathFinalService => {
                class == HeroClass::Necromancer && v <= 1. && s > 0. && s <= 30.
            }
            Kind::CheatDeathIndestructible => {
                class == HeroClass::Crusader && v <= 5. && s > 0. && s <= 5.
            }
            Kind::HealthyHitAttackSpeed => class == HeroClass::Monk && v <= 5. && s > 0. && s < 1.,
            Kind::NearbyDeathRestore => {
                class == HeroClass::WitchDoctor && v < 1. && s > 0. && s <= 200.
            }
            Kind::KillPrimaryStack => {
                class == HeroClass::Barbarian && v <= 1. && s > 0. && s <= 60.
            }
            Kind::MoveDistanceDamage => class == HeroClass::Monk && v <= 5. && s > 0. && s <= 200.,
            Kind::NearbyEnemyDamageCap => {
                class == HeroClass::Monk && v <= 1. && s > 0. && s <= 200.
            }
            Kind::StillRegenStacks => {
                class == HeroClass::DemonHunter && v <= 1. && (1. ..=20.).contains(&s)
            }
            Kind::StillArmorResistDamage => {
                class == HeroClass::Wizard && v <= 30. && s > 0. && s <= 5.
            }
            Kind::GlobeRegenSpeedStacks => {
                class == HeroClass::Barbarian && v <= 1. && s > 0. && s <= 1.
            }
            Kind::GlobeManaIntStacks => {
                class == HeroClass::WitchDoctor && v <= 1. && s > 0. && s <= 1.
            }
            Kind::TripleSkillGroupBonus => {
                class == HeroClass::Crusader && v < 1. && s > 0. && s < 1.
            }
        }
    }

    pub fn valid_extra(self, extra: [f32; 2]) -> bool {
        let [e0, e1] = extra;
        if !e0.is_finite() || !e1.is_finite() || e0 < 0. || e1 < 0. {
            return false;
        }
        match self.kind {
            Kind::CheatDeathNearDeath
            | Kind::CheatDeathSpiritVessel
            | Kind::CheatDeathAwareness
            | Kind::CheatDeathFinalService => e0 > 0. && e0 <= 300. && e1 == 0.,
            Kind::CheatDeathNervesOfSteel | Kind::CheatDeathIndestructible => {
                e0 > 0. && e0 <= 30. && e1 > 0. && e1 <= 300.
            }
            Kind::CheatDeathShieldShock => e0 > 0. && e0 <= 30. && e1 > 0. && e1 <= 300.,
            Kind::HealthyHitAttackSpeed => e0 > 0. && e0 <= 30. && e1 == 0.,
            Kind::NearbyDeathRestore => e0 > 0. && e0 <= 30. && e1 == 0.,
            Kind::KillPrimaryStack => (1. ..=100.).contains(&e0) && e1 == 0.,
            Kind::MoveDistanceDamage => e0 > 0. && e0 <= 60. && e1 == 0.,
            Kind::NearbyEnemyDamageCap => e0 >= self.value && e0 <= 5. && e1 == 0.,
            Kind::StillRegenStacks => e0 > 0. && e0 <= 60. && e1 == 0.,
            Kind::StillArmorResistDamage => e0 > 0. && e0 <= 5. && e1 == 0.,
            Kind::GlobeRegenSpeedStacks | Kind::GlobeManaIntStacks => {
                e0 > 0. && e0 <= 60. && (1. ..=50.).contains(&e1)
            }
            Kind::TripleSkillGroupBonus => e0 > 0. && e0 <= 5. && e1 == 0.,
            _ => e0 == 0. && e1 == 0.,
        }
    }

    #[cfg(test)]
    pub(crate) fn apply(self, stats: &mut DerivedStats) {
        self.apply_full(stats, None, [0., 0.]);
    }

    pub(crate) fn apply_full(
        self,
        stats: &mut DerivedStats,
        healing: Option<f32>,
        extra: [f32; 2],
    ) {
        let Self {
            class,
            kind,
            value: v,
            secondary: s,
            ..
        } = self;
        let [e0, e1] = extra;
        let curve = healing.filter(|h| h.is_finite() && *h > 0.);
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
            Kind::SlowedOrColdTarget => stats.passives.slowed_or_cold_target = v,
            Kind::HatredSpenderSlow => stats.passives.hatred_spender_slow = Some((v, s)),
            Kind::HitMoveSpeed => stats.passives.hit_move_speed = Some((v, s)),
            Kind::LightningStun => stats.passives.lightning_stun = Some((v, s)),
            Kind::ArcaneSlow => stats.passives.arcane_slow = Some((v, s)),
            Kind::PoisonWeaken => stats.passives.poison_weaken = Some((v, s)),
            Kind::DamageWeaken => stats.passives.damage_weaken = Some((v, s)),
            Kind::ArcaneReserve => {
                stats.resources[1].max += v;
                stats.resources[1].regen += s;
            }
            Kind::GlassCannon => {
                stats.passives.all_damage += v;
                let keep = (1. - s).max(0.);
                stats.armor *= keep;
                stats.all_resist *= keep;
                for r in &mut stats.resist {
                    *r *= keep;
                }
            }
            Kind::PierceTheVeil => {
                stats.passives.all_damage += v;
                stats.passives.mana_cost_increase += s;
            }
            Kind::ManaAttunement => {
                stats.passives.mana_max_pct += v;
                stats.passives.mana_regen_pct += s;
            }
            Kind::Perfectionist => {
                stats.passives.discipline_cost_reduction =
                    combine(stats.passives.discipline_cost_reduction, v);
                let boost = 1. + s;
                stats.armor *= boost;
                stats.all_resist *= boost;
                for r in &mut stats.resist {
                    *r *= boost;
                }
            }
            Kind::SteadyAim => stats.passives.steady_aim = Some((s * s, v)),
            Kind::Animosity => {
                stats.passives.fury_gen_bonus += v;
                stats.resources[2].max += s;
            }
            Kind::FireConflagration => stats.passives.fire_conflag = Some((v, s)),
            Kind::StandAlone => stats.passives.stand_alone = Some((v, s)),
            Kind::Harmony => {
                let orig = stats.resist;
                let sum: f32 = orig[..6].iter().map(|r| r.max(0.)).sum();
                for (i, r) in stats.resist.iter_mut().enumerate() {
                    let own = if i < 6 { orig[i].max(0.) } else { 0. };
                    *r += (sum - own) * v;
                }
            }
            Kind::JungleFortitude => {
                stats.damage_reduction = combine(stats.damage_reduction, v);
                stats.passives.pet_damage_reduction =
                    combine(stats.passives.pet_damage_reduction, v);
            }
            Kind::HoldYourGround => {
                stats.passives.no_dodge = true;
                if stats.shield_block.is_some() {
                    stats.block_chance = (stats.block_chance + v * 100.).min(75.0);
                }
            }
            Kind::HolyCause => {
                stats.passives.all_damage += v;
                stats.passives.holy_heal_pct += s;
            }
            Kind::BloodRitual => {
                stats.passives.mana_from_hp = v;
                stats.passives.max_hp_regen_pct += s;
            }
            Kind::GalvanizingWard => stats.passives.galvanizing_ward = Some((v, s)),
            Kind::SpiritGenSpeed => stats.passives.spirit_gen_speed += v,
            Kind::SignatureArcanePower => stats.passives.signature_arcane += v,
            Kind::SpiritManaReturn => stats.passives.spirit_mana_return = Some((v, s)),
            Kind::MantraResonance => stats.passives.mantra_resonance = Some((v, s)),
            Kind::BloodIsPower => stats.passives.blood_is_power = Some((v, s)),
            Kind::GrislyTribute => stats.passives.minion_loh_pct += v,
            Kind::RigorMortis => stats.passives.rigor_mortis = Some((v, s)),
            // Skill-targeted passives bind to specific CASC skill SNOs on HeroSim.
            Kind::SkillGroupAttackSpeed
            | Kind::SkillGroupDamage
            | Kind::SkillGroupDamageAndCooldown
            | Kind::DistantSkillDamage
            | Kind::SkillCastResource
            | Kind::SkillHitManaRegen
            | Kind::SkillGroupCooldown
            | Kind::SkillCostAndCooldown
            | Kind::SkillHitRoot
            | Kind::SkillCastMoveSpeed => {}
            Kind::ResourceSpentHeal => {
                let Some(h) = curve else { return };
                let slot = match class {
                    HeroClass::Barbarian => 2,
                    HeroClass::Monk => 3,
                    HeroClass::Crusader => 7,
                    _ => return,
                };
                stats.resources[slot].life_per_spent += v * h + stats.health_globe_bonus * s;
            }
            Kind::VigilantRegen => {
                if let Some(h) = curve {
                    stats.life_regen += v * h;
                }
                for x in &mut stats.element_reduction[1..] {
                    *x = combine(*x, s);
                }
            }
            Kind::BlockHeal => {
                if let Some(h) = curve {
                    stats.passives.heal_on_block += v * h;
                }
            }
            Kind::LeechLifeOnHit => {
                if let Some(h) = curve {
                    stats.life_on_hit += v * h + stats.life_on_kill * s;
                }
            }
            Kind::HighResourceDamage => stats.passives.high_resource_dmg = Some((s, v)),
            Kind::LowHealthFuryGuard => stats.passives.low_health_fury_guard = Some((v, s)),
            Kind::PetHealthAndCap => {
                stats.max_hp *= 1. + v;
            }
            Kind::PetDamageAndCap | Kind::SkillOrChillWeaken | Kind::SkillCastInvuln => {}
            Kind::SignatureEmpower => {
                stats.passives.signature_empower = Some((v, s.round().clamp(1., 20.) as u8));
            }
            Kind::ElementalExposure => stats.passives.elemental_exposure = Some((v, s)),
            Kind::CheatDeathNearDeath => {
                stats.passives.cheat_death = Some(CheatDeathSpec::NearDeath {
                    restore_frac: v,
                    invuln: s,
                    icd: e0,
                });
            }
            Kind::CheatDeathNervesOfSteel => {
                stats.passives.cheat_death = Some(CheatDeathSpec::NervesOfSteel {
                    hp_frac: v,
                    dr: s,
                    dur: e0,
                    icd: e1,
                });
            }
            Kind::CheatDeathSpiritVessel | Kind::CheatDeathAwareness => {
                stats.passives.cheat_death = Some(CheatDeathSpec::RestoreInvuln {
                    hp_frac: v,
                    invuln: s,
                    icd: e0,
                });
            }
            Kind::CheatDeathShieldShock => {
                stats.passives.cheat_death = Some(CheatDeathSpec::ShieldShock {
                    shield_frac: v,
                    dur: s,
                    stun: e0,
                    icd: e1,
                });
            }
            Kind::CheatDeathFinalService => {
                stats.passives.cheat_death = Some(CheatDeathSpec::FinalService {
                    per_minion_frac: v,
                    invuln: s,
                    icd: e0,
                });
            }
            Kind::CheatDeathIndestructible => {
                stats.passives.cheat_death = Some(CheatDeathSpec::Indestructible {
                    dmg_bonus: v,
                    lok: curve.map_or(0., |h| s * h),
                    dur: e0,
                    icd: e1,
                });
            }
            Kind::HealthyHitAttackSpeed => stats.passives.healthy_hit_as = Some((v, s, e0)),
            Kind::NearbyDeathRestore => stats.passives.nearby_death_restore = Some((v, s, e0)),
            Kind::KillPrimaryStack => {
                stats.passives.kill_primary_stack = Some((v, s, e0.round().clamp(1., 100.) as u8));
            }
            Kind::MoveDistanceDamage => stats.passives.move_dist_dmg = Some((v, s, e0)),
            Kind::NearbyEnemyDamageCap => {
                stats.passives.nearby_enemy_dmg_cap = Some((v, s * s, e0));
            }
            Kind::StillRegenStacks => {
                stats.passives.still_regen_stacks = Some((v, s.round().clamp(1., 20.) as u8, e0));
            }
            Kind::StillArmorResistDamage => stats.passives.still_ward = Some((v, s, e0)),
            Kind::GlobeRegenSpeedStacks => {
                stats.passives.globe_regen_speed =
                    Some((v, s, e0, e1.round().clamp(1., 50.) as u8));
            }
            Kind::GlobeManaIntStacks => {
                stats.passives.globe_mana_int = Some((v, s, e0, e1.round().clamp(1., 50.) as u8));
            }
            Kind::TripleSkillGroupBonus => {}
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
            Kind::SlowedOrColdTarget => format!("对减速或寒冷目标的伤害 +{pct:.1}%"),
            Kind::HatredSpenderSlow => format!("憎恨消耗技能命中使目标减速 {pct:.1}%，持续 {s} 秒"),
            Kind::HitMoveSpeed => format!("命中敌人后移动速度 +{pct:.1}%，持续 {s} 秒"),
            Kind::LightningStun => format!("闪电伤害有 {pct:.1}% 几率使目标昏迷 {s} 秒"),
            Kind::ArcaneSlow => format!("奥术伤害使目标减速 {pct:.1}%，持续 {s} 秒"),
            Kind::PoisonWeaken => format!("毒素伤害使目标伤害降低 {pct:.1}%，持续 {s} 秒"),
            Kind::DamageWeaken => format!("造成伤害使目标伤害降低 {pct:.1}%，持续 {s} 秒"),
            Kind::ArcaneReserve => format!("奥能上限 +{v}，每秒回复 +{s:.1}"),
            Kind::GlassCannon => {
                format!("伤害 +{pct:.1}%，护甲和抗性 -{:.1}%", s * 100.)
            }
            Kind::PierceTheVeil => {
                format!("伤害 +{pct:.1}%，法力消耗 +{:.1}%", s * 100.)
            }
            Kind::ManaAttunement => {
                format!("法力上限 +{pct:.1}%，每秒恢复法力上限的 {:.1}%", s * 100.)
            }
            Kind::Perfectionist => {
                format!("戒律消耗 -{pct:.1}%，护甲和抗性 +{:.1}%", s * 100.)
            }
            Kind::SteadyAim => format!("{s} 码内无敌人时伤害 +{pct:.1}%"),
            Kind::Animosity => format!("怒气生成 +{pct:.1}%，怒气上限 +{s}"),
            Kind::FireConflagration => {
                format!("火焰伤害使目标受暴击几率 +{pct:.1}%，持续 {s} 秒")
            }
            Kind::StandAlone => {
                format!("护甲 +{pct:.1}%，每名仆从降低 {:.1}%", s * 100.)
            }
            Kind::Harmony => format!("单一元素抗性的 {pct:.1}% 转为其他元素抗性"),
            Kind::JungleFortitude => format!("你和宠物受到的伤害降低 {pct:.1}%"),
            Kind::HoldYourGround => format!("无法躲闪，持盾格挡几率 +{pct:.1}%"),
            Kind::HolyCause => {
                format!(
                    "武器伤害 +{pct:.1}%，神圣伤害治疗 {:.1}% 生命上限",
                    s * 100.
                )
            }
            Kind::BloodRitual => {
                format!(
                    "{pct:.1}% 法力消耗改为生命支付，每秒恢复 {:.1}% 生命上限",
                    s * 100.
                )
            }
            Kind::GalvanizingWard => {
                format!("{s} 秒未受伤时获得 {pct:.1}% 生命上限护盾")
            }
            Kind::SpiritGenSpeed => format!("内力生成技能攻速 +{pct:.1}%"),
            Kind::SignatureArcanePower => format!("修为法术造成伤害时回复 {v} 点奥能"),
            Kind::SpiritManaReturn => format!("鬼魂法术在 {s} 秒内返还 {v} 点法力"),
            Kind::MantraResonance => {
                format!("真言消耗 -{pct:.1}%，激活真言时每秒恢复 {s} 点内力")
            }
            Kind::BloodIsPower => {
                format!("累计损失 {pct:.1}% 生命上限后冷却缩短 {:.1}%", s * 100.)
            }
            Kind::GrislyTribute => format!("仆从命中为你恢复 {pct:.1}% 击中回血"),
            Kind::RigorMortis => format!("毒性技能使敌人移速和攻速降低 {pct:.1}%，持续 {s} 秒"),
            Kind::SkillGroupAttackSpeed => format!("指定技能攻击速度提高 {pct:.1}%"),
            Kind::SkillGroupDamage => format!("指定技能伤害提高 {pct:.1}%"),
            Kind::SkillGroupDamageAndCooldown => {
                format!("指定技能伤害 +{pct:.1}%，盾闪冷却缩短 {:.1}%", s * 100.)
            }
            Kind::DistantSkillDamage => format!("指定技能对 {s} 码外敌人伤害 +{pct:.1}%"),
            Kind::SkillCastResource => format!("触发指定技能时获得 {v} 点怒气"),
            Kind::SkillHitManaRegen => {
                format!("指定技能造成伤害时法力恢复 +{pct:.1}%，持续 {s} 秒")
            }
            Kind::SkillGroupCooldown => format!("指定技能冷却时间缩短 {pct:.1}%"),
            Kind::SkillCostAndCooldown => format!("指定技能消耗与冷却降低 {pct:.1}%"),
            Kind::SkillHitRoot => format!("指定技能有 {pct:.1}% 几率禁锢敌人 {s} 秒"),
            Kind::SkillCastMoveSpeed => {
                format!("施放指定技能后移动速度 +{pct:.1}%，持续 {s} 秒")
            }
            Kind::ResourceSpentHeal => {
                format!("消耗资源回复生命，附加 {:.1}% 生命球治疗加成", s * 100.)
            }
            Kind::VigilantRegen => {
                format!("生命回复提高，非物理伤害降低 {:.1}%", s * 100.)
            }
            Kind::BlockHeal => "成功格挡时回复生命".into(),
            Kind::LeechLifeOnHit => {
                format!("提高击中回血，附加 {:.1}% 击杀回血", s * 100.)
            }
            Kind::HighResourceDamage => {
                format!("怒气高于 {:.0}% 时伤害 +{pct:.1}%", s * 100.)
            }
            Kind::LowHealthFuryGuard => {
                format!(
                    "生命低于 {pct:.1}% 时减伤与怒气减耗 {:.1}%，耗怒回血翻倍",
                    s * 100.
                )
            }
            Kind::PetHealthAndCap => {
                format!("自身与指定召唤物生命 +{pct:.1}%，僵尸犬上限 +{s}")
            }
            Kind::PetDamageAndCap => {
                format!("指定召唤物伤害 +{pct:.1}%，僵尸犬上限 +{s}")
            }
            Kind::SkillOrChillWeaken => {
                format!("指定技能或减速/寒冷命中使敌人伤害 -{pct:.1}%，持续 {s} 秒")
            }
            Kind::SignatureEmpower => {
                format!("施放 {s} 次修为法术后下一个非修为法术伤害 +{pct:.1}%")
            }
            Kind::ElementalExposure => {
                format!("每种奥冰火电伤害使目标受伤害 +{pct:.1}%，持续 {s} 秒")
            }
            Kind::SkillCastInvuln => {
                format!("施放指定技能后免疫生命损失 {v} 秒（冷却 {s} 秒）")
            }
            Kind::CheatDeathNearDeath => {
                format!("免死恢复 {pct:.0}% 生命与内力并免疫 {s} 秒")
            }
            Kind::CheatDeathNervesOfSteel => {
                format!("免死保留 {pct:.0}% 生命并减伤 {:.0}%", s * 100.)
            }
            Kind::CheatDeathSpiritVessel | Kind::CheatDeathAwareness => {
                format!("免死恢复 {pct:.0}% 生命并免疫 {s} 秒")
            }
            Kind::CheatDeathShieldShock => {
                format!("免死获得 {pct:.0}% 生命护盾并震晕周围敌人")
            }
            Kind::CheatDeathFinalService => {
                format!("免死免疫 {s} 秒，每名仆从恢复 {pct:.0}% 生命")
            }
            Kind::CheatDeathIndestructible => {
                format!("免死免疫并使伤害 +{pct:.0}% 且击杀回血")
            }
            Kind::HealthyHitAttackSpeed => {
                format!("攻击高于 {:.0}% 生命目标时攻速 +{pct:.0}%", s * 100.)
            }
            Kind::NearbyDeathRestore => {
                format!("{s} 码内敌人死亡回复 {pct:.1}% 生命法力并减冷却")
            }
            Kind::KillPrimaryStack => {
                format!("击杀叠加力量 +{pct:.1}%/层，持续 {s} 秒")
            }
            Kind::MoveDistanceDamage => format!("每移动 {s} 码伤害 +{pct:.0}%"),
            Kind::NearbyEnemyDamageCap => format!("{s} 码内每名敌人使伤害 +{pct:.0}%"),
            Kind::StillRegenStacks => format!("静止每秒叠加 {pct:.1}% 生命回复，最高 {s} 层"),
            Kind::StillArmorResistDamage => {
                format!("静止 {v:.1} 秒提高 {:.0}% 护甲抗性与伤害", s * 100.)
            }
            Kind::GlobeRegenSpeedStacks => {
                format!("生命球叠加 {pct:.1}% 回血与 {:.1}% 移速", s * 100.)
            }
            Kind::GlobeManaIntStacks => {
                format!("生命球回复 {pct:.0}% 法力并叠加 {:.0}% 智力", s * 100.)
            }
            Kind::TripleSkillGroupBonus => {
                format!("战马冷却 -{pct:.0}%、轰击冷却 -{:.0}%、斗阵增伤", s * 100.)
            }
        }
    }
}

// Reductions compose on the remaining fraction of the original quantity.
fn combine(points: f32, fraction: f32) -> f32 {
    points + (100. - points).max(0.) * fraction
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CheatDeathSpec {
    NearDeath {
        restore_frac: f32,
        invuln: f32,
        icd: f32,
    },
    NervesOfSteel {
        hp_frac: f32,
        dr: f32,
        dur: f32,
        icd: f32,
    },
    RestoreInvuln {
        hp_frac: f32,
        invuln: f32,
        icd: f32,
    },
    ShieldShock {
        shield_frac: f32,
        dur: f32,
        stun: f32,
        icd: f32,
    },
    FinalService {
        per_minion_frac: f32,
        invuln: f32,
        icd: f32,
    },
    Indestructible {
        dmg_bonus: f32,
        lok: f32,
        dur: f32,
        icd: f32,
    },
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
    slowed_or_cold_target: f32,
    pub(crate) hatred_spender_slow: Option<(f32, f32)>,
    pub(crate) hit_move_speed: Option<(f32, f32)>,
    pub(crate) lightning_stun: Option<(f32, f32)>,
    pub(crate) arcane_slow: Option<(f32, f32)>,
    pub(crate) poison_weaken: Option<(f32, f32)>,
    pub(crate) damage_weaken: Option<(f32, f32)>,
    pub(crate) all_damage: f32,
    pub(crate) mana_cost_increase: f32,
    pub(crate) mana_max_pct: f32,
    pub(crate) mana_regen_pct: f32,
    pub(crate) discipline_cost_reduction: f32,
    pub(crate) steady_aim: Option<(f32, f32)>,
    pub(crate) fury_gen_bonus: f32,
    pub(crate) fire_conflag: Option<(f32, f32)>,
    pub(crate) stand_alone: Option<(f32, f32)>,
    pub(crate) pet_damage_reduction: f32,
    pub(crate) no_dodge: bool,
    pub(crate) holy_heal_pct: f32,
    pub(crate) mana_from_hp: f32,
    pub(crate) max_hp_regen_pct: f32,
    pub(crate) galvanizing_ward: Option<(f32, f32)>,
    pub(crate) spirit_gen_speed: f32,
    pub(crate) signature_arcane: f32,
    pub(crate) spirit_mana_return: Option<(f32, f32)>,
    pub(crate) mantra_resonance: Option<(f32, f32)>,
    pub(crate) blood_is_power: Option<(f32, f32)>,
    pub(crate) minion_loh_pct: f32,
    pub(crate) rigor_mortis: Option<(f32, f32)>,
    pub(crate) heal_on_block: f32,
    pub(crate) high_resource_dmg: Option<(f32, f32)>,
    pub(crate) low_health_fury_guard: Option<(f32, f32)>,
    pub(crate) signature_empower: Option<(f32, u8)>,
    pub(crate) elemental_exposure: Option<(f32, f32)>,
    pub(crate) cheat_death: Option<CheatDeathSpec>,
    pub(crate) healthy_hit_as: Option<(f32, f32, f32)>,
    pub(crate) nearby_death_restore: Option<(f32, f32, f32)>,
    pub(crate) kill_primary_stack: Option<(f32, f32, u8)>,
    pub(crate) move_dist_dmg: Option<(f32, f32, f32)>,
    pub(crate) nearby_enemy_dmg_cap: Option<(f32, f32, f32)>,
    pub(crate) still_regen_stacks: Option<(f32, u8, f32)>,
    pub(crate) still_ward: Option<(f32, f32, f32)>,
    pub(crate) globe_regen_speed: Option<(f32, f32, f32, u8)>,
    pub(crate) globe_mana_int: Option<(f32, f32, f32, u8)>,
}

impl Bonuses {
    /// Multiple statuses in the same condition award the bonus only once.
    pub(crate) fn control(
        self,
        slowed: bool,
        chilled: bool,
        frozen: bool,
        blind: bool,
        stunned: bool,
    ) -> f32 {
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
        let slowed_or_cold = if slowed || chilled {
            self.slowed_or_cold_target
        } else {
            0.
        };
        (1. + cold) * (1. + disabled) * (1. + slowed_or_cold)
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

    #[test]
    fn on_hit_and_slowed_passives_enforce_class_bounds_and_control_overlap() {
        let cases = [
            (Kind::SlowedOrColdTarget, HeroClass::DemonHunter, 0.2, 0.),
            (Kind::HatredSpenderSlow, HeroClass::DemonHunter, 0.8, 2.),
            (Kind::HitMoveSpeed, HeroClass::DemonHunter, 0.2, 4.),
            (Kind::LightningStun, HeroClass::Wizard, 0.15, 1.5),
            (Kind::ArcaneSlow, HeroClass::Wizard, 0.8, 2.),
            (Kind::PoisonWeaken, HeroClass::WitchDoctor, 0.25, 5.),
            (Kind::DamageWeaken, HeroClass::Monk, 0.2, 4.),
        ];
        for (kind, class, value, secondary) in cases {
            let r = Rule {
                class,
                kind,
                value,
                secondary,
                grant: None,
            };
            assert!(r.valid(), "{kind:?} should be valid");
            let wrong = if class == HeroClass::Barbarian {
                HeroClass::Monk
            } else {
                HeroClass::Barbarian
            };
            assert!(!Rule { class: wrong, ..r }.valid());
            assert!(!Rule { value: 0., ..r }.valid());
            assert!(!Rule { value: 1.5, ..r }.valid());
            if secondary == 0. {
                assert!(!Rule { secondary: 1., ..r }.valid());
            } else {
                assert!(!Rule { secondary: 0., ..r }.valid());
                assert!(!Rule {
                    secondary: 31.,
                    ..r
                }
                .valid());
            }
        }
        let mut s = DerivedStats::default();
        Rule {
            class: HeroClass::DemonHunter,
            kind: Kind::SlowedOrColdTarget,
            value: 0.2,
            secondary: 0.,
            grant: None,
        }
        .apply(&mut s);
        assert_eq!(s.passives.control(false, false, false, false, false), 1.);
        assert_eq!(s.passives.control(true, false, false, false, false), 1.2);
        assert_eq!(s.passives.control(false, true, false, false, false), 1.2);
        // Overlapping slowed + chilled grants the Cull the Weak bonus only once.
        assert_eq!(s.passives.control(true, true, false, false, false), 1.2);
        assert_eq!(s.passives.control(false, false, true, true, true), 1.);
    }
}
