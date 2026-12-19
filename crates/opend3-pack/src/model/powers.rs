//! Generic power archetypes: every monster and hero skill is executed by a small set of
//! data-parameterized components instead of per-skill code.

use opend3_formats::casc::CascArchive;

/// What a power does, as far as the simulation needs to know.
#[derive(Clone, Debug, PartialEq)]
pub enum PowerArchetype {
    Melee,
}

/// Classify a power from its data, or `None` when no generic component handles it yet.
/// The classifier is filled in by milestone D2; until then nothing is data-driven.
pub fn classify(_arc: &CascArchive, _power_sno: i32) -> Option<PowerArchetype> {
    None
}
