//! Parser for SNO `AnimSet` records (version 24), including `parent_animset_sno` inheritance.

use std::collections::HashMap;

use crate::casc::CascArchive;
use crate::{read_i32, read_sno_header, read_u32, FormatError, Result, SerData};

pub const EXPECTED_ANIMSET_VERSION: u32 = 24;
const MAX_STANCES: usize = 30;
const STANCE_STRIDE: usize = 16;

/// Canonical `AnimSet` tag IDs shared across actors and stances.
pub mod anim_tag {
    pub const IDLE: u32 = 0x11000;
    pub const TOWN_IDLE: u32 = 0x11150;
    pub const DEATH: u32 = 0x11010;
    pub const DEATH_ALT: u32 = 0x12100;
    pub const HIT: u32 = 0x11020;
    pub const RUN: u32 = 0x11060;
    pub const WALK: u32 = 0x11070;
    pub const ATTACK1: u32 = 0x11090;
    pub const ATTACK2: u32 = 0x110A0;
}

/// Weapon stance indices inside `AnimSet`.
pub mod stance {
    pub const DEFAULT: usize = 0;
    pub const ONE_HAND_SLASH: usize = 2;
    pub const TWO_HAND_SLASH: usize = 4;
}

#[derive(Clone, Debug)]
pub struct AnimSet {
    pub version: u32,
    pub sno_id: i32,
    pub parent_sno: i32,
    /// Per-stance `tag_id -> anim_sno` map (`0` is the base/default stance).
    pub stances: Vec<HashMap<u32, i32>>,
}

impl AnimSet {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x30 {
            return Err(FormatError::Invalid("AnimSet SNO too short".into()));
        }
        let parent_sno = read_i32(buf, 0x1C)?;
        let mut stances = Vec::with_capacity(MAX_STANCES);
        for si in 0..MAX_STANCES {
            let off = 0x20 + si * STANCE_STRIDE;
            if off + 8 > buf.len() {
                break;
            }
            let ser = SerData::read(buf, off)?;
            let mut map = HashMap::new();
            if ser.size >= 4 {
                if let Ok(sub) = ser.slice(buf) {
                    let cnt = read_u32(sub, 0)? as usize;
                    let actual = cnt.min((sub.len().saturating_sub(4)) / 12);
                    for ti in 0..actual {
                        let tp = 4 + ti * 12;
                        let tag_id = read_u32(sub, tp + 4)?;
                        let anim_sno = read_i32(sub, tp + 8)?;
                        if anim_sno > 0 {
                            map.insert(tag_id, anim_sno);
                        }
                    }
                }
            }
            stances.push(map);
        }
        Ok(Self {
            version,
            sno_id,
            parent_sno,
            stances,
        })
    }

    pub fn get(&self, stance_idx: usize, tag_id: u32) -> Option<i32> {
        self.stances
            .get(stance_idx)
            .and_then(|m| m.get(&tag_id).copied())
            .or_else(|| {
                if stance_idx != stance::DEFAULT {
                    self.stances.first().and_then(|m| m.get(&tag_id).copied())
                } else {
                    None
                }
            })
    }
}

/// Resolve the first matching `tag_id` in `tags`, walking up `parent_sno` (max depth 4).
pub fn resolve_anim_tag(
    arc: &CascArchive,
    cache: &mut HashMap<i32, Option<AnimSet>>,
    animset_sno: i32,
    stance_idx: usize,
    tags: &[u32],
) -> Option<i32> {
    if animset_sno <= 0 {
        return None;
    }
    for &tag in tags {
        let mut cur = animset_sno;
        for _ in 0..5 {
            if cur <= 0 {
                break;
            }
            let aset = cache
                .entry(cur)
                .or_insert_with(|| arc.read_sno(cur).ok().and_then(|b| AnimSet::parse(&b).ok()))
                .clone();
            let Some(aset) = aset else { break };
            if let Some(found) = aset.get(stance_idx, tag) {
                return Some(found);
            }
            cur = aset.parent_sno;
        }
    }
    None
}
