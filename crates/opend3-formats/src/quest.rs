//! Parsers for SNO `Quest` (group 31, version 135) and `QuestRange` (group 58, version 22).

use crate::{read_i32, read_sno_header, FormatError, Result, SerData};

pub const EXPECTED_QUEST_VERSION: u32 = 135;
pub const EXPECTED_QUEST_RANGE_VERSION: u32 = 22;
const QUEST_STEP_STRIDE: usize = 88;

#[derive(Clone, Debug)]
pub struct Quest {
    pub version: u32,
    pub sno_id: i32,
    pub quest_type: i32,
    pub number_of_steps: i32,
    pub act_index: i32,
    pub unassigned_bytes: usize,
    pub steps_bytes: usize,
    pub completion_bytes: usize,
    pub parsed_step_count: usize,
}

impl Quest {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x10 + 0x78 {
            return Err(FormatError::Invalid("Quest SNO too short".into()));
        }
        let quest_type = read_i32(buf, 0x10 + 0x0C)?;
        let number_of_steps = read_i32(buf, 0x10 + 0x10)?;
        let act_index = read_i32(buf, 0x10 + 0x14)?;
        let unassigned_bytes = SerData::read(buf, 0x10 + 0x38)
            .and_then(|s| s.slice(buf))
            .map_or(0, |b| b.len());
        let steps_bytes = SerData::read(buf, 0x10 + 0x58)
            .and_then(|s| s.slice(buf))
            .map_or(0, |b| b.len());
        let completion_bytes = SerData::read(buf, 0x10 + 0x68)
            .and_then(|s| s.slice(buf))
            .map_or(0, |b| b.len());
        let parsed_step_count = if number_of_steps > 0 {
            number_of_steps as usize
        } else {
            (steps_bytes / QUEST_STEP_STRIDE).max(1)
        };
        Ok(Self {
            version,
            sno_id,
            quest_type,
            number_of_steps,
            act_index,
            unassigned_bytes,
            steps_bytes,
            completion_bytes,
            parsed_step_count,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuestRange {
    pub version: u32,
    pub sno_id: i32,
    pub start_quest_sno: i32,
    pub start_step_id: i32,
    pub end_quest_sno: i32,
    pub end_step_id: i32,
}

impl QuestRange {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x10 + 0x20 {
            return Err(FormatError::Invalid("QuestRange SNO too short".into()));
        }
        Ok(Self {
            version,
            sno_id,
            start_quest_sno: read_i32(buf, 0x10 + 0x0C)?,
            start_step_id: read_i32(buf, 0x10 + 0x10)?,
            end_quest_sno: read_i32(buf, 0x10 + 0x14)?,
            end_step_id: read_i32(buf, 0x10 + 0x18)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn parses_synthetic_quest_and_range() {
        let mut qbuf = vec![0u8; 0x10 + 0x100];
        qbuf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        qbuf[4..8].copy_from_slice(&EXPECTED_QUEST_VERSION.to_le_bytes());
        qbuf[0x10..0x14].copy_from_slice(&72061i32.to_le_bytes());
        qbuf[0x10 + 0x10..0x10 + 0x14].copy_from_slice(&6i32.to_le_bytes());
        let q = Quest::parse(&qbuf).unwrap();
        assert_eq!(q.sno_id, 72061);
        assert_eq!(q.parsed_step_count, 6);

        let mut rbuf = vec![0u8; 0x40];
        rbuf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        rbuf[4..8].copy_from_slice(&EXPECTED_QUEST_RANGE_VERSION.to_le_bytes());
        rbuf[0x10..0x14].copy_from_slice(&123i32.to_le_bytes());
        let r = QuestRange::parse(&rbuf).unwrap();
        assert_eq!(r.sno_id, 123);
    }
}
