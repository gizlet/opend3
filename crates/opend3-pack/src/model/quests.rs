//! Quests and conversations decoded from their data records.
//!
//! `Quest` (group 31) body layout (offsets after the 16-byte SNO header):
//! - `0x38` SerData: unassigned step (24-byte entries; word 0 = first step id)
//! - `0x58` SerData: steps, 176 bytes each; words 2/3 = name offset/length, word 4 = id,
//!   words 34/35 = objective-set SerData (24 bytes each: word 0 = next step, words 4/5 =
//!   objectives SerData, 88 bytes each. Word 8 is the item GBID, words 12/13 point to the trigger name.
//! - `0x68` SerData: completion records, 24 bytes each, word 4 = terminal step id.
//!
//! `Conversation` (group 12) body: `0xA8` primary NPC actor, `0xAC..0xBC` alternate NPCs,
//! `0xC8` SerData of 1184-byte tree nodes (word 0 type, word 2 line id, word 3 speaker,
//! children SerData in the last 8 bytes). Text lives in StringList `Conv_<name>`
//! (`line<id>[variant]`), voices in SoundBank `D_<name>` (entries `<id:03><Speaker>`).

use std::collections::HashMap;

use opend3_formats::casc::CascArchive;
use opend3_formats::soundbank::SoundBank;
use opend3_formats::stringlist::StringList;
use opend3_formats::{read_i32, SnoGroup};

use super::DataModel;

use opend3_formats::quest::{Quest, QuestRange, QUEST_STEP_STRIDE as STEP_STRIDE};
const SET_STRIDE: usize = 24;
const OBJECTIVE_STRIDE: usize = 88;
const NODE_STRIDE: usize = 1184;
const NODE_LINE: i32 = 3;
const NODE_RANDOM: i32 = 4;

/// Objective types as stored in data.
pub mod objective_type {
    pub const CONVERSATION: i32 = 0;
    pub const ITEM: i32 = 1;
    pub const KILL_ACTOR: i32 = 2;
    pub const INTERACT_ACTOR: i32 = 3;
    pub const ENTER_LEVEL_AREA: i32 = 4;
    pub const ENTER_SCENE: i32 = 5;
    pub const ENTER_WORLD: i32 = 6;
    pub const TRIGGER: i32 = 7;
    pub const QUEST_COMPLETED: i32 = 8;
    pub const TIMED_EVENT: i32 = 10;
    pub const KILL_GROUP: i32 = 11;
    pub const DESTROY_ACTOR: i32 = 12;
    pub const CONDITION: i32 = 13;
    pub const GROUP_EVENT: i32 = 14;
}

#[derive(Clone, Debug)]
pub struct ObjectivePlan {
    pub id: i32,
    pub kind: i32,
    pub count: i32,
    pub group1: i32,
    pub sno1: i32,
    pub group2: i32,
    pub sno2: i32,
    /// Signed GameBalance ID. Only -1 is the empty sentinel.
    pub gbid: i32,
    /// Signed item reference in the final condition fields, if present.
    pub condition_item: i32,
    pub trigger: String,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct ObjectiveSetPlan {
    pub next_step: i32,
    pub objectives: Vec<ObjectivePlan>,
}

#[derive(Clone, Debug)]
pub struct StepPlan {
    pub id: i32,
    pub name: String,
    pub title: String,
    /// The first level-area hint in the step. This is not an enter-area event.
    pub area_hint: Option<i32>,
    pub sets: Vec<ObjectiveSetPlan>,
}

/// A quest's decoded steps and objectives.
#[derive(Clone, Debug)]
pub struct QuestPlan {
    pub sno: i32,
    pub name: String,
    pub title: String,
    pub description: String,
    pub first_step: i32,
    /// The unassigned step has its own objective sets. Alternate start
    /// destinations can skip ordinary objectives and are kept separately.
    pub entries: Vec<ObjectiveSetPlan>,
    pub steps: Vec<StepPlan>,
    pub completions: Vec<i32>,
}

impl QuestPlan {
    pub fn step(&self, id: i32) -> Option<&StepPlan> {
        self.steps.iter().find(|s| s.id == id)
    }

    /// Steps reachable from the first one, in play order (breadth-first along next links).
    pub fn chain(&self) -> Vec<&StepPlan> {
        let mut out: Vec<&StepPlan> = Vec::new();
        let mut queue = vec![self.first_step];
        while let Some(id) = queue.first().copied() {
            queue.remove(0);
            let Some(s) = self.step(id) else { continue };
            if out.iter().any(|o| o.id == id) {
                continue;
            }
            out.push(s);
            for set in &s.sets {
                if !queue.contains(&set.next_step) {
                    queue.push(set.next_step);
                }
            }
        }
        out
    }
}

#[derive(Clone, Debug)]
pub struct ConvLinePlan {
    pub line_id: i32,
    pub speaker: u8,
    /// `(variant, text)`; `""` is the default text.
    pub texts: Vec<(String, String)>,
    /// `(hero rig or tagged NPC subtitle key, sound bank entry index)`.
    pub voices: Vec<(String, u32)>,
}

/// A conversation's decoded lines.
#[derive(Clone, Debug)]
pub struct ConversationPlan {
    pub sno: i32,
    pub name: String,
    /// Speaker slot actors: `[primary, alt1..alt4]` (`-1` empty).
    pub npcs: [i32; 5],
    pub lines: Vec<ConvLinePlan>,
    /// Localized voice bank (`-1` none).
    pub voice_bank: i32,
}

fn body(raw: &[u8]) -> &[u8] {
    raw.get(0x10..).unwrap_or(&[])
}

fn ser(body: &[u8], at: usize) -> Option<(usize, usize)> {
    let off = read_i32(body, at).ok()?;
    let size = read_i32(body, at + 4).ok()?;
    if off <= 0 || size <= 0 || off as usize + size as usize > body.len() {
        return None;
    }
    Some((off as usize, size as usize))
}

fn words(body: &[u8], off: usize, n: usize) -> Vec<i32> {
    (0..n)
        .map(|i| read_i32(body, off + i * 4).unwrap_or(-1))
        .collect()
}

fn string_map(arc: &CascArchive, name: &str) -> HashMap<String, String> {
    arc.find_sno(SnoGroup::StringList as i32, name)
        .and_then(|sid| arc.read_sno(sid).ok())
        .and_then(|b| StringList::parse(&b).ok())
        .map(|sl| sl.to_map())
        .unwrap_or_default()
}

fn objective_record(b: &[u8], at: usize, text: &HashMap<String, String>) -> Option<ObjectivePlan> {
    b.get(at..at.checked_add(OBJECTIVE_STRIDE)?)?;
    let o = words(b, at, 9);
    let trigger = ser(b, at + 48)
        .and_then(|(offset, size)| std::str::from_utf8(&b[offset..offset + size]).ok())
        .unwrap_or_default()
        .split('\0')
        .next()
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some(ObjectivePlan {
        id: o[0],
        kind: o[1],
        count: o[3],
        group1: o[4],
        sno1: o[5],
        group2: o[6],
        sno2: o[7],
        gbid: o[8],
        condition_item: read_i32(b, at + 80).ok()?,
        trigger,
        text: text
            .get(&format!("objective{}desc", o[0]))
            .map(|s| strip_markup(s))
            .unwrap_or_default(),
    })
}

/// BossEncounter's QuestRange uses a SerData of (quest, step, quest, step)
/// tuples. The four header words preceding it are not the range endpoints.
pub(super) fn encounter_ranges(raw: &[u8]) -> Vec<[i32; 4]> {
    QuestRange::parse(raw)
        .map(|r| r.intervals)
        .unwrap_or_default()
}

/// Strip `{c_yellow}`-style markup from localized text.
pub fn strip_markup(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0;
    for ch in s.chars() {
        match ch {
            '{' => depth += 1,
            '}' if depth > 0 => depth -= 1,
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out.trim().to_string()
}

// The unassigned step and regular steps use the same objective-set layout.
fn objective_sets(
    b: &[u8],
    at: usize,
    text: &HashMap<String, String>,
) -> Option<Vec<ObjectiveSetPlan>> {
    let mut sets = Vec::new();
    if let Some((eo, es)) = ser(b, at) {
        if es % SET_STRIDE != 0 {
            return None;
        }
        for j in 0..es / SET_STRIDE {
            let e = words(b, eo + j * SET_STRIDE, SET_STRIDE / 4);
            let mut objectives = Vec::new();
            if let Some((oo, os)) = ser(b, eo + j * SET_STRIDE + 16) {
                if os % OBJECTIVE_STRIDE != 0 {
                    return None;
                }
                for i in 0..os / OBJECTIVE_STRIDE {
                    objectives.push(objective_record(b, oo + i * OBJECTIVE_STRIDE, text)?);
                }
            }
            sets.push(ObjectiveSetPlan {
                next_step: e[0],
                objectives,
            });
        }
    }
    Some(sets)
}

/// Decode a quest's steps and objectives.
pub fn decode(arc: &CascArchive, quest_sno: i32) -> Option<QuestPlan> {
    let raw = arc.read_sno(quest_sno).ok()?;
    decode_quest_data(arc, quest_sno, &raw, Quest::parse(&raw).ok()?)
}

pub(super) fn decode_quest_data(
    arc: &CascArchive,
    quest_sno: i32,
    raw: &[u8],
    quest: Quest,
) -> Option<QuestPlan> {
    let b = body(raw);
    let name = arc.sno_name(quest_sno)?.to_string();
    if quest.sno_id != quest_sno {
        return None;
    }
    let text = string_map(arc, &format!("Quest_{name}"));
    let entries = objective_sets(b, 0x38, &text)?;
    let first_step = entries.first()?.next_step;
    let (soff, ssize) = ser(b, 0x58)?;
    if ssize % STEP_STRIDE != 0 {
        return None;
    }
    let completions = ser(b, 0x68)
        .into_iter()
        .flat_map(|(off, len)| {
            b[off..off + len]
                .as_chunks::<24>()
                .0
                .iter()
                .filter_map(|row| read_i32(row, 16).ok())
        })
        .collect();
    let mut steps = Vec::new();
    for k in 0..ssize / STEP_STRIDE {
        let w = words(b, soff + k * STEP_STRIDE, STEP_STRIDE / 4);
        let (no, nl) = (w[2].max(0) as usize, w[3].max(0) as usize);
        let sname = b
            .get(no..no + nl)
            .map(|s| {
                let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                String::from_utf8_lossy(&s[..end]).into_owned()
            })
            .unwrap_or_default();
        let id = w[4];
        let sets = objective_sets(b, soff + k * STEP_STRIDE + 34 * 4, &text)?;
        let title = ["splash", "header", "bnettext"]
            .iter()
            .filter_map(|k| text.get(&format!("step{id}{k}")))
            .map(|s| strip_markup(s))
            .find(|s| !s.is_empty())
            .unwrap_or_else(|| sname.clone());
        steps.push(StepPlan {
            id,
            name: sname,
            title,
            area_hint: arc
                .toc_entry(w[29])
                .filter(|e| e.group == SnoGroup::LevelArea as i32)
                .map(|e| e.sno_id),
            sets,
        });
    }
    if steps.is_empty() {
        return None;
    }
    Some(QuestPlan {
        sno: quest_sno,
        title: text
            .get("name")
            .map(|s| strip_markup(s))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| name.clone()),
        description: text
            .get("description")
            .map(|s| strip_markup(s))
            .unwrap_or_default(),
        name,
        first_step,
        entries,
        completions,
        steps,
    })
}

fn collect_lines(b: &[u8], off: usize, size: usize, depth: u32, out: &mut Vec<(i32, u8)>) {
    if depth > 6 {
        return;
    }
    for k in 0..size / NODE_STRIDE {
        let o = off + k * NODE_STRIDE;
        if o + NODE_STRIDE > b.len() {
            return;
        }
        let kind = read_i32(b, o).unwrap_or(-1);
        let children = ser(b, o + NODE_STRIDE - 8).filter(|(_, s)| s % NODE_STRIDE == 0);
        match kind {
            NODE_LINE => {
                let line = read_i32(b, o + 8).unwrap_or(-1);
                let speaker = read_i32(b, o + 12).unwrap_or(-1);
                if line >= 0 && (0..=8).contains(&speaker) && !out.iter().any(|(l, _)| *l == line) {
                    out.push((line, speaker as u8));
                }
            }
            NODE_RANDOM => {
                // One of the children plays: keep the first.
                if let Some((co, _)) = children {
                    collect_lines(b, co, NODE_STRIDE, depth + 1, out);
                }
                continue;
            }
            _ => {}
        }
        if kind != NODE_LINE {
            if let Some((co, cs)) = children {
                collect_lines(b, co, cs, depth + 1, out);
            }
        }
    }
}

// After the line number, a hero take names the rig. An NPC take names
// the complete actor (which can contain digits and underscores) followed
// by the optional class/gender key of the *listener*. Require the same
// localized subtitle key before accepting any NPC variant.
fn voice_selector(
    suffix: &str,
    speaker: u8,
    actor: Option<&str>,
    texts: &[(String, String)],
) -> Option<String> {
    use opend3_sim::skills::HeroClass;
    use opend3_sim::story::{hero_variant_prefix, HERO_GENDER_SUFFIX};
    let known_class = |s: &str| HeroClass::ALL.iter().any(|&c| s == hero_variant_prefix(c));
    if speaker == 0 {
        let class = suffix.strip_suffix(HERO_GENDER_SUFFIX)?;
        return known_class(class).then(|| suffix.to_owned());
    }
    let actor = actor.filter(|s| !s.is_empty())?;
    let (name, key) = suffix.split_at_checked(actor.len())?;
    if !name.eq_ignore_ascii_case(actor)
        || !texts.iter().any(|(k, v)| k == key && !v.trim().is_empty())
    {
        return None;
    }
    (key.is_empty()
        || key == HERO_GENDER_SUFFIX
        || known_class(key)
        || key
            .strip_suffix(HERO_GENDER_SUFFIX)
            .is_some_and(known_class))
    .then(|| format!("@{key}"))
}

/// Decode a conversation's lines, text variants and voice bank entries.
pub fn decode_conversation(arc: &CascArchive, conv_sno: i32) -> Option<ConversationPlan> {
    if arc.toc_entry(conv_sno)?.group != SnoGroup::Conversation as i32 {
        return None;
    }
    let raw = arc.read_sno(conv_sno).ok()?;
    decode_conversation_data(arc, conv_sno, &raw)
}

pub(super) fn decode_conversation_data(
    arc: &CascArchive,
    conv_sno: i32,
    raw: &[u8],
) -> Option<ConversationPlan> {
    let b = body(raw);
    let name = arc.sno_name(conv_sno)?.to_string();
    let mut npcs = [-1i32; 5];
    for (i, n) in npcs.iter_mut().enumerate() {
        *n = read_i32(b, 0xA8 + i * 4).unwrap_or(-1);
    }
    let (no, ns) = ser(b, 0xC8)?;
    let mut ids = Vec::new();
    collect_lines(b, no, ns, 0, &mut ids);
    let text = string_map(arc, &format!("Conv_{name}"));
    let voice_bank = arc
        .find_sno(SnoGroup::SoundBank as i32, &format!("D_{name}"))
        .unwrap_or(-1);
    let bank = (voice_bank > 0)
        .then(|| {
            arc.read_sno(voice_bank)
                .ok()
                .and_then(|r| SoundBank::parse(&r).ok())
        })
        .flatten();
    let mut lines = Vec::new();
    for (line_id, speaker) in ids {
        let key = format!("line{line_id}");
        let mut texts: Vec<(String, String)> = text
            .iter()
            .filter_map(|(k, v)| {
                let rest = k.strip_prefix(&key)?;
                (rest.chars().all(|c| c.is_ascii_alphabetic()) && !v.trim().is_empty())
                    .then(|| (rest.to_string(), strip_markup(v)))
            })
            .collect();
        texts.sort();
        let mut voices = Vec::new();
        if let Some(bank) = &bank {
            let actor = speaker
                .checked_sub(1)
                .and_then(|i| npcs.get(i as usize))
                .and_then(|&id| arc.toc_entry(id))
                .filter(|e| e.group == SnoGroup::Actor as i32)
                .map(|e| e.name.as_str());
            let prefix = format!("{line_id:03}");
            for e in &bank.entries {
                let Some(rest) = e.name.strip_prefix(&prefix) else {
                    continue;
                };
                let suffix = rest.to_ascii_lowercase();
                let Some(selector) = voice_selector(&suffix, speaker, actor, &texts) else {
                    continue;
                };
                if e.encoded_bytes > 0
                    && arc.has_sub(voice_bank, e.index)
                    && !voices.iter().any(|(key, _)| key == &selector)
                {
                    voices.push((selector, e.index));
                }
            }
        }
        if texts.is_empty() && voices.is_empty() {
            continue;
        }
        lines.push(ConvLinePlan {
            line_id,
            speaker,
            texts,
            voices,
        });
    }
    Some(ConversationPlan {
        sno: conv_sno,
        name,
        npcs,
        lines,
        voice_bank,
    })
}

/// Only objective SNO pairs are references. In particular, a step's word 34
/// is a byte offset and can coincidentally be a valid conversation ID.
fn conversation_refs(b: &[u8], mut named: impl FnMut(&str) -> Option<i32>) -> Vec<i32> {
    let steps = ser(b, 0x58)
        .filter(|(_, len)| len % STEP_STRIDE == 0)
        .into_iter()
        .flat_map(|(off, len)| (0..len / STEP_STRIDE).map(move |i| off + i * STEP_STRIDE + 34 * 4));
    let mut out = Vec::new();
    let text = HashMap::new();
    for at in std::iter::once(0x38).chain(steps) {
        let Some(sets) = objective_sets(b, at, &text) else {
            continue;
        };
        for o in sets.into_iter().flat_map(|s| s.objectives) {
            for (group, id) in [(o.group1, o.sno1), (o.group2, o.sno2)] {
                if group == SnoGroup::Conversation as i32 && id > 0 {
                    out.push(id);
                }
            }
            if o.kind == objective_type::CONDITION && !o.trigger.is_empty() {
                out.extend(named(&o.trigger));
            }
        }
    }
    out
}

/// Conversations referenced by entry, auxiliary and regular objective sets.
pub fn act_conversations(arc: &CascArchive, model: &DataModel, quests: &[i32]) -> Vec<i32> {
    let mut out = Vec::new();
    for &q in quests {
        let Ok(raw) = arc.read_sno(q) else { continue };
        for id in conversation_refs(body(&raw), |name| {
            arc.find_sno(SnoGroup::Conversation as i32, name)
                .filter(|&id| model.group_of(id) == Some(SnoGroup::Conversation as i32))
        }) {
            // Keep even unreadable typed references visible to coverage.
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bank_suffix_must_match_the_line_speaker() {
        let npc = Some("Guard_2_A");
        let texts = ["", "m", "f", "wiz", "wizf", "unknown"].map(|k| (k.into(), "line".into()));
        let select = |s| voice_selector(s, 2, npc, &texts);
        assert_eq!(select("guard_2_a").as_deref(), Some("@"));
        assert_eq!(select("guard_2_am").as_deref(), Some("@m"));
        assert_eq!(select("guard_2_awiz").as_deref(), Some("@wiz"));
        assert_eq!(select("guard_2_awizf"), None);
        assert_eq!(select("guard_2_aunknown"), None);
        for wrong in [
            "guard_2_af",
            "guard_2_abarb",
            "guard",
            "0guard_2_a",
            "barbm",
        ] {
            assert_eq!(select(wrong), None);
        }
        assert_eq!(
            voice_selector("barbm", 0, None, &texts).as_deref(),
            Some("barbm")
        );
        assert_eq!(voice_selector("barbf", 0, None, &texts), None);
        assert_eq!(voice_selector("otherm", 0, None, &texts), None);
        assert_eq!(voice_selector("guard_2_a", 1, None, &texts), None);
    }

    #[test]
    fn signed_item_and_bounded_event_name() {
        let mut b = [0u8; 96];
        b[32..36].copy_from_slice(&(-42i32).to_le_bytes());
        b[80..84].copy_from_slice(&(-123i32).to_le_bytes());
        b[48..52].copy_from_slice(&88i32.to_le_bytes());
        b[52..56].copy_from_slice(&8i32.to_le_bytes());
        b[88..].copy_from_slice(b"switch\0x");
        let o = objective_record(&b, 0, &HashMap::new()).unwrap();
        assert_eq!(
            (o.gbid, o.condition_item, o.trigger.as_str()),
            (-42, -123, "switch")
        );
        b[52] = 9;
        assert!(objective_record(&b, 0, &HashMap::new())
            .unwrap()
            .trigger
            .is_empty());
        assert!(objective_record(&b[..87], 0, &HashMap::new()).is_none());
    }

    #[test]
    fn range_reads_the_indirect_table() {
        let mut raw = [0u8; 64];
        raw[0..4].copy_from_slice(&opend3_formats::SNO_MAGIC.to_le_bytes());
        raw[4..8]
            .copy_from_slice(&opend3_formats::quest::EXPECTED_QUEST_RANGE_VERSION.to_le_bytes());
        raw[28..32].copy_from_slice(&1i32.to_le_bytes());
        for (i, value) in [32i32, 16, 20, 6, 20, 2].iter().enumerate() {
            raw[40 + i * 4..44 + i * 4].copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(encounter_ranges(&raw), [[20, 6, 20, 2]]);
        assert!(encounter_ranges(&raw[..63]).is_empty());
    }

    #[test]
    fn conversations_use_entry_and_step_fields_only() {
        let mut b = [0u8; 640];
        for (at, value) in [
            (0x38, 128i32),
            (0x3c, 24),
            (144, 152),
            (148, 88),
            (168, 12),
            (172, 1001),
            (0x58, 240),
            (0x5c, 176),
            (376, 416),
            (380, 24),
            (432, 440),
            (436, 176),
            (456, 1),
            (460, 1002),
            (464, 12),
            (468, 1003),
            (532, 13),
            (576, 616),
            (580, 4),
        ] {
            b[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
        b[616..620].copy_from_slice(b"cue\0");
        assert_eq!(
            conversation_refs(&b, |s| (s == "cue").then_some(1004)),
            [1001, 1003, 1004]
        );
        assert_eq!(conversation_refs(&b[..615], |_| None), [1001]);
    }
}
