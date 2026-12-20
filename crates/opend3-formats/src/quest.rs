//! Parsers for SNO `Quest` (group 31, version 135) and `QuestRange` (group 58, version 22).

use crate::{read_i32, read_sno_header, FormatError, Result, SerData};

pub const EXPECTED_QUEST_VERSION: u32 = 135;
pub const EXPECTED_QUEST_RANGE_VERSION: u32 = 22;
pub const QUEST_STEP_STRIDE: usize = 176;
const QUEST_SET_STRIDE: usize = 24;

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
        if version != EXPECTED_QUEST_VERSION {
            return Err(FormatError::Unsupported(format!("Quest version {version}")));
        }
        let quest_type = read_i32(buf, 0x10 + 0x0C)?;
        let number_of_steps = read_i32(buf, 0x10 + 0x10)?;
        let act_index = read_i32(buf, 0x10 + 0x14)?;
        let unassigned_bytes = SerData::read(buf, 0x48)?.slice(buf)?.len();
        let steps_bytes = SerData::read(buf, 0x68)?.slice(buf)?.len();
        let completion_bytes = SerData::read(buf, 0x78)?.slice(buf)?.len();
        let parsed_step_count = steps_bytes / QUEST_STEP_STRIDE;
        if !unassigned_bytes.is_multiple_of(QUEST_SET_STRIDE)
            || !steps_bytes.is_multiple_of(QUEST_STEP_STRIDE)
            || !completion_bytes.is_multiple_of(QUEST_SET_STRIDE)
            || usize::try_from(number_of_steps).ok() != Some(parsed_step_count)
        {
            return Err(FormatError::Invalid(
                "inconsistent quest table sizes".into(),
            ));
        }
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuestRange {
    pub version: u32,
    pub sno_id: i32,
    /// Ordered (start quest, start step, end quest, end step) tuples. Negative
    /// endpoints are sentinels. A single marker can have several intervals.
    pub intervals: Vec<[i32; 4]>,
}

impl QuestRange {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if version != EXPECTED_QUEST_RANGE_VERSION {
            return Err(FormatError::Unsupported(format!(
                "QuestRange version {version}"
            )));
        }
        let count = read_i32(buf, 0x1c)?;
        let table = SerData::read(buf, 0x28)?;
        let (rows, tail) = table.slice(buf)?.as_chunks::<16>();
        if table.offset < 0x20
            || rows.is_empty()
            || !tail.is_empty()
            || usize::try_from(count).ok() != Some(rows.len())
        {
            return Err(FormatError::Invalid("inconsistent quest intervals".into()));
        }
        let intervals = rows
            .iter()
            .map(|r| std::array::from_fn(|i| i32::from_le_bytes(r.as_chunks::<4>().0[i])))
            .collect();
        Ok(Self {
            version,
            sno_id,
            intervals,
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
        qbuf[0x20..0x24].copy_from_slice(&1i32.to_le_bytes());
        assert!(Quest::parse(&qbuf).is_err());
        qbuf[0x68..0x6c].copy_from_slice(&0x80i32.to_le_bytes());
        qbuf[0x6c..0x70].copy_from_slice(&176i32.to_le_bytes());
        qbuf.resize(0x90 + QUEST_STEP_STRIDE, 0);
        let q = Quest::parse(&qbuf).unwrap();
        assert_eq!(q.sno_id, 72061);
        assert_eq!(q.parsed_step_count, 1);
        assert!(Quest::parse(&qbuf[..qbuf.len() - 1]).is_err());
        qbuf[0x6c..0x70].copy_from_slice(&88i32.to_le_bytes());
        assert!(Quest::parse(&qbuf).is_err());
        qbuf[0x20..0x24].fill(0);
        qbuf[0x6c..0x70].fill(0);
        assert_eq!(Quest::parse(&qbuf).unwrap().parsed_step_count, 0);

        let mut rbuf = vec![0u8; 0x50];
        rbuf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        rbuf[4..8].copy_from_slice(&EXPECTED_QUEST_RANGE_VERSION.to_le_bytes());
        rbuf[0x10..0x14].copy_from_slice(&123i32.to_le_bytes());
        for (k, v) in [2i32, 0, 0, 32, 32, 1, 5, 2, 3, -1, 4, 8, 7]
            .into_iter()
            .enumerate()
        {
            rbuf[28 + 4 * k..32 + 4 * k].copy_from_slice(&v.to_le_bytes());
        }
        let r = QuestRange::parse(&rbuf).unwrap();
        assert_eq!(r.sno_id, 123);
        assert_eq!(r.intervals, [[1, 5, 2, 3], [-1, 4, 8, 7]]);
        for (offset, v) in [(4, 21i32), (28, 1), (40, 16), (44, 31)] {
            let mut bad = rbuf.clone();
            bad[offset..offset + 4].copy_from_slice(&v.to_le_bytes());
            assert!(QuestRange::parse(&bad).is_err());
        }
    }
}
