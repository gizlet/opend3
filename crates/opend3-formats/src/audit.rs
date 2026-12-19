//! Full-archive SNO parser audit (`opend3 audit`) verifying zero-panic parsing across
//! every entry in a user-owned CASC installation.

use std::collections::BTreeSet;
use std::panic::{catch_unwind, AssertUnwindSafe};

use crate::actor::Actor;
use crate::anim::Anim;
use crate::animset::AnimSet;
use crate::appearance::Appearance;
use crate::casc::CascArchive;
use crate::conversation::{BossEncounter, Conversation, Lore};
use crate::gamebalance::GameBalance;
use crate::globals::Globals;
use crate::markerset::MarkerSet;
use crate::monster::Monster;
use crate::power::Power;
use crate::quest::{Quest, QuestRange};
use crate::scene::Scene;
use crate::skillkit::SkillKit;
use crate::soundbank::{Sound, SoundBank};
use crate::stringlist::StringList;
use crate::vfx::{
    parse_anim2d, parse_anim_tree, parse_cloth, parse_effect_group, parse_explosion, parse_light,
    parse_particle, parse_rope, parse_trail, parse_ui, parse_weather,
};
use crate::world_data::{
    parse_adventure, parse_condition, parse_level_area, parse_recipe, parse_scene_group, ActRecord,
    EncounterRecord, ShakeRecord, WorldRecord,
};
use crate::{read_sno_header, SnoGroup};

#[derive(Clone, Debug)]
pub struct GroupAudit {
    pub group: i32,
    pub name: &'static str,
    pub mode: &'static str,
    pub total: usize,
    pub checked: usize,
    pub ok: usize,
    pub err: usize,
    pub panicked: usize,
    pub missing: usize,
    pub sample_errors: Vec<String>,
}

/// Sweep `arc` and attempt to parse every SNO record in the requested groups (or all groups).
pub fn audit_archive(
    arc: &CascArchive,
    only_group: Option<i32>,
    limit_per_group: Option<usize>,
) -> Vec<GroupAudit> {
    let mut groups: BTreeSet<i32> = BTreeSet::new();
    if let Some(g) = only_group {
        groups.insert(g);
    } else {
        for e in arc.all_toc_entries() {
            groups.insert(e.group);
        }
    }

    let mut results = Vec::with_capacity(groups.len());
    for g in groups {
        let entries = arc.all_in_group(g);
        let total = entries.len();
        let mode = parser_mode_label(g);
        let mut audit = GroupAudit {
            group: g,
            name: SnoGroup::name_from_id(g),
            mode,
            total,
            checked: 0,
            ok: 0,
            err: 0,
            panicked: 0,
            missing: 0,
            sample_errors: Vec::new(),
        };
        let cap = limit_per_group.unwrap_or(usize::MAX);
        for entry in entries.into_iter().take(cap) {
            audit.checked += 1;
            let Ok(raw) = arc.read_sno(entry.sno_id) else {
                audit.missing += 1;
                continue;
            };
            let res = catch_unwind(AssertUnwindSafe(|| parse_one(g, &raw)));
            match res {
                Ok(Ok(())) => audit.ok += 1,
                Ok(Err(msg)) => {
                    audit.err += 1;
                    if audit.sample_errors.len() < 3 {
                        audit
                            .sample_errors
                            .push(format!("{} ({}): {msg}", entry.name, entry.sno_id));
                    }
                }
                Err(_) => {
                    audit.panicked += 1;
                    if audit.sample_errors.len() < 3 {
                        audit
                            .sample_errors
                            .push(format!("{} ({}): PANIC", entry.name, entry.sno_id));
                    }
                }
            }
        }
        results.push(audit);
    }
    results
}

fn parser_mode_label(group: i32) -> &'static str {
    match group {
        1 | 2 | 6 | 7 | 8 | 9 | 11 | 12 | 14 | 15 | 17 | 20 | 21 | 22 | 23 | 24 | 25 | 27 | 29
        | 31 | 32 | 33 | 34 | 38 | 39 | 40 | 41 | 42 | 45 | 46 | 47 | 48 | 49 | 51 | 56 | 58
        | 59 | 64 | 66 => "full",
        _ => "header",
    }
}

fn parse_one(group: i32, raw: &[u8]) -> std::result::Result<(), String> {
    match group {
        1 => Actor::parse(raw).map(|_| ()),
        2 => parse_adventure(raw).map(|_| ()),
        6 => Anim::parse(raw).map(|_| ()),
        7 => parse_anim2d(raw).map(|_| ()),
        8 => AnimSet::parse(raw).map(|_| ()),
        9 => Appearance::parse(raw).map(|_| ()),
        11 => parse_cloth(raw).map(|_| ()),
        12 => Conversation::parse(raw).map(|_| ()),
        14 => parse_effect_group(raw).map(|_| ()),
        15 => EncounterRecord::parse(raw).map(|_| ()),
        17 => parse_explosion(raw).map(|_| ()),
        20 => GameBalance::parse(raw).map(|_| ()),
        21 => Globals::parse(raw).map(|_| ()),
        22 => parse_level_area(raw).map(|_| ()),
        23 => parse_light(raw).map(|_| ()),
        24 => MarkerSet::parse(raw).map(|_| ()),
        25 => Monster::parse(raw).map(|_| ()),
        27 => parse_particle(raw).map(|_| ()),
        29 => Power::parse(raw).map(|_| ()),
        31 => Quest::parse(raw).map(|_| ()),
        32 => parse_rope(raw).map(|_| ()),
        33 => Scene::parse(raw).map(|_| ()),
        34 => parse_scene_group(raw).map(|_| ()),
        38 => ShakeRecord::parse(raw).map(|_| ()),
        39 => SkillKit::parse(raw).map(|_| ()),
        40 => Sound::parse(raw).map(|_| ()),
        41 => SoundBank::parse(raw).map(|_| ()),
        42 => StringList::parse(raw).map(|_| ()),
        45 => parse_trail(raw).map(|_| ()),
        46 => parse_ui(raw).map(|_| ()),
        47 => parse_weather(raw).map(|_| ()),
        48 => WorldRecord::parse(raw).map(|_| ()),
        49 => parse_recipe(raw).map(|_| ()),
        51 => parse_condition(raw).map(|_| ()),
        56 => ActRecord::parse(raw).map(|_| ()),
        58 => QuestRange::parse(raw).map(|_| ()),
        59 => Lore::parse(raw).map(|_| ()),
        64 => BossEncounter::parse(raw).map(|_| ()),
        66 => parse_anim_tree(raw).map(|_| ()),
        _ => read_sno_header(raw).map(|_| ()),
    }
    .map_err(|e| e.to_string())
}
