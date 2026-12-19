//! Parser for SNO `Act` records (group 56): the act's waypoint table and its story quests.
//!
//! Layout (offsets absolute, file header included):
//! - `0x1C`: `SerData` of the act's ordered story `Quest` SNOs (`i32` each).
//! - `0x30`: inline table of [`ACT_WAYPOINT_SLOTS`] 40-byte waypoint entries:
//!   `+0x00 i32 kind`, `+0x04 Worlds SNO`, `+0x08 LevelArea SNO`, `+0x0C..0x18` GUID,
//!   `+0x18 QuestRange SNO` (the story range in which the waypoint is usable).

use crate::{read_i32, read_sno_header, FormatError, Result, SerData};

pub const ACT_WAYPOINT_SLOTS: usize = 100;
const WAYPOINT_TABLE: usize = 0x30;
const WAYPOINT_STRIDE: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActWaypoint {
    pub kind: i32,
    pub world_sno: i32,
    pub level_area_sno: i32,
    pub quest_range_sno: i32,
}

#[derive(Clone, Debug)]
pub struct Act {
    pub version: u32,
    pub sno_id: i32,
    pub quests: Vec<i32>,
    pub waypoints: Vec<ActWaypoint>,
}

impl Act {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x28 {
            return Err(FormatError::Invalid("Act SNO too short".into()));
        }
        let quests = SerData::read(buf, 0x1C)
            .and_then(|s| s.slice(buf))
            .map(|b| {
                (0..b.len() / 4)
                    .filter_map(|i| read_i32(b, i * 4).ok())
                    .filter(|&q| q > 0)
                    .collect()
            })
            .unwrap_or_default();
        let mut waypoints = Vec::new();
        for i in 0..ACT_WAYPOINT_SLOTS {
            let p = WAYPOINT_TABLE + i * WAYPOINT_STRIDE;
            if p + WAYPOINT_STRIDE > buf.len() {
                break;
            }
            let world_sno = read_i32(buf, p + 0x04)?;
            let level_area_sno = read_i32(buf, p + 0x08)?;
            if world_sno <= 0 || level_area_sno <= 0 {
                continue;
            }
            waypoints.push(ActWaypoint {
                kind: read_i32(buf, p)?,
                world_sno,
                level_area_sno,
                quest_range_sno: read_i32(buf, p + 0x18)?,
            });
        }
        Ok(Self {
            version,
            sno_id,
            quests,
            waypoints,
        })
    }

    /// Distinct `(world, level_area)` pairs in table order.
    pub fn areas(&self) -> Vec<(i32, i32)> {
        let mut out: Vec<(i32, i32)> = Vec::new();
        for w in &self.waypoints {
            let key = (w.world_sno, w.level_area_sno);
            if !out.contains(&key) {
                out.push(key);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn parses_synthetic_act() {
        let mut buf = vec![0u8; 0x30 + ACT_WAYPOINT_SLOTS * WAYPOINT_STRIDE + 0x40];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&70015i32.to_le_bytes());
        let qoff = (buf.len() - 0x10 - 8) as u32;
        buf[0x1C..0x20].copy_from_slice(&qoff.to_le_bytes());
        buf[0x20..0x24].copy_from_slice(&8u32.to_le_bytes());
        let qa = 0x10 + qoff as usize;
        buf[qa..qa + 4].copy_from_slice(&87700i32.to_le_bytes());
        buf[qa + 4..qa + 8].copy_from_slice(&72095i32.to_le_bytes());
        let e = 0x30;
        buf[e..e + 4].copy_from_slice(&1i32.to_le_bytes());
        buf[e + 4..e + 8].copy_from_slice(&71150i32.to_le_bytes());
        buf[e + 8..e + 12].copy_from_slice(&19947i32.to_le_bytes());
        buf[e + 0x18..e + 0x1C].copy_from_slice(&78918i32.to_le_bytes());
        let a = Act::parse(&buf).unwrap();
        assert_eq!(a.quests, vec![87700, 72095]);
        assert_eq!(a.waypoints.len(), 1);
        assert_eq!(a.areas(), vec![(71150, 19947)]);
        assert_eq!(a.waypoints[0].quest_range_sno, 78918);
    }
}
