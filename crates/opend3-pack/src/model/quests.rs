//! Quests and conversations decoded from their data records.
//!
//! `Quest` (group 31) body layout (offsets after the 16-byte SNO header):
//! - `0x38` SerData: unassigned step (24-byte entries; word 0 = first step id)
//! - `0x58` SerData: steps, 176 bytes each; words 2/3 = name offset/length, word 4 = id,
//!   words 34/35 = objective-set SerData (24 bytes each: word 0 = next step, words 4/5 =
//!   objectives SerData, 88 bytes each: id, type, ?, count, group1, sno1, group2, sno2, gbid)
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

const STEP_STRIDE: usize = 176;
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
    pub const KILL_GROUP: i32 = 11;
    pub const DESTROY_ACTOR: i32 = 12;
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
    pub steps: Vec<StepPlan>,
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
    /// `(variant, sound bank entry index)`; variant is the lower-case speaker suffix.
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

/// Decode a quest's steps and objectives.
pub fn decode(arc: &CascArchive, quest_sno: i32) -> Option<QuestPlan> {
    let raw = arc.read_sno(quest_sno).ok()?;
    let b = body(&raw);
    let name = arc.sno_name(quest_sno)?.to_string();
    let first_step = ser(b, 0x38).and_then(|(o, _)| read_i32(b, o).ok())?;
    let (soff, ssize) = ser(b, 0x58)?;
    let text = string_map(arc, &format!("Quest_{name}"));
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
        let mut sets = Vec::new();
        if let Some((eo, es)) = ser(b, soff + k * STEP_STRIDE + 34 * 4) {
            for j in 0..es / SET_STRIDE {
                let e = words(b, eo + j * SET_STRIDE, SET_STRIDE / 4);
                let mut objectives = Vec::new();
                if let Some((oo, os)) = ser(b, eo + j * SET_STRIDE + 16) {
                    for i in 0..os / OBJECTIVE_STRIDE {
                        let o = words(b, oo + i * OBJECTIVE_STRIDE, 8);
                        objectives.push(ObjectivePlan {
                            id: o[0],
                            kind: o[1],
                            count: o[3],
                            group1: o[4],
                            sno1: o[5],
                            group2: o[6],
                            sno2: o[7],
                            text: text
                                .get(&format!("objective{}desc", o[0]))
                                .map(|s| strip_markup(s))
                                .unwrap_or_default(),
                        });
                    }
                }
                sets.push(ObjectiveSetPlan {
                    next_step: e[0],
                    objectives,
                });
            }
        }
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

/// Decode a conversation's lines, text variants and voice bank entries.
pub fn decode_conversation(arc: &CascArchive, conv_sno: i32) -> Option<ConversationPlan> {
    let raw = arc.read_sno(conv_sno).ok()?;
    let b = body(&raw);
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
            let prefix = format!("{line_id:03}");
            for e in &bank.entries {
                if e.encoded_bytes == 0 {
                    continue;
                }
                if let Some(rest) = e.name.strip_prefix(&prefix) {
                    if rest.chars().all(|c| c.is_ascii_alphabetic()) {
                        voices.push((rest.to_ascii_lowercase(), e.index));
                    }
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

/// Conversations referenced from an act's quest records.
pub fn act_conversations(arc: &CascArchive, model: &DataModel, quests: &[i32]) -> Vec<i32> {
    let mut out = Vec::new();
    for &q in quests {
        let Ok(raw) = arc.read_sno(q) else {
            continue;
        };
        for off in (0x14..raw.len().saturating_sub(3)).step_by(4) {
            let v = read_i32(&raw, off).unwrap_or(-1);
            if v > 0
                && model.group_of(v) == Some(SnoGroup::Conversation as i32)
                && !out.contains(&v)
            {
                out.push(v);
            }
        }
    }
    out
}
