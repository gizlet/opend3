//! Parser for SNO `SkillKit` records (group 39, version 26).
//!
//! Each hero (and follower) `SkillKit` lists its passive and active `Power` SNO IDs
//! along with skill category and unlock level.

use crate::{read_i32, read_sno_header, FormatError, Result, SerData};

pub const EXPECTED_SKILLKIT_VERSION: u32 = 26;
const PASSIVE_STRIDE: usize = 16;
const ACTIVE_STRIDE: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassiveSkillRow {
    pub power_sno: i32,
    pub unlock_level: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ActiveSkillRow {
    pub power_sno: i32,
    pub category: i32,
    /// v26 group at +8, distinct from the coarse category at +4.
    pub skill_group: i32,
    pub unlock_level: i32,
}

#[derive(Clone, Debug)]
pub struct SkillKit {
    pub version: u32,
    pub sno_id: i32,
    pub passives: Vec<PassiveSkillRow>,
    pub actives: Vec<ActiveSkillRow>,
}

impl SkillKit {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x10 + 0x30 {
            return Err(FormatError::Invalid("SkillKit SNO too short".into()));
        }
        let passive_data = SerData::read(buf, 0x10 + 0x18)?.slice(buf)?;
        let active_data = SerData::read(buf, 0x10 + 0x28)?.slice(buf)?;

        if version == EXPECTED_SKILLKIT_VERSION
            && (!active_data.len().is_multiple_of(ACTIVE_STRIDE)
                || !passive_data.len().is_multiple_of(PASSIVE_STRIDE))
        {
            return Err(FormatError::Invalid("incomplete SkillKit row".into()));
        }
        let mut passives = Vec::with_capacity(passive_data.len() / PASSIVE_STRIDE);
        for chunk in passive_data.as_chunks::<PASSIVE_STRIDE>().0 {
            let power_sno = read_i32(chunk, 0)?;
            let unlock_level = read_i32(chunk, 8)?;
            if power_sno > 0 {
                passives.push(PassiveSkillRow {
                    power_sno,
                    unlock_level,
                });
            }
        }

        let mut actives = Vec::with_capacity(active_data.len() / ACTIVE_STRIDE);
        for chunk in active_data.as_chunks::<ACTIVE_STRIDE>().0 {
            let power_sno = read_i32(chunk, 0)?;
            let category = read_i32(chunk, 4)?;
            let unlock_level = read_i32(chunk, 12)?;
            if power_sno > 0 {
                actives.push(ActiveSkillRow {
                    power_sno,
                    category,
                    skill_group: read_i32(chunk, 8)?,
                    unlock_level,
                });
            }
        }

        Ok(Self {
            version,
            sno_id,
            passives,
            actives,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn parses_synthetic_skillkit() {
        let mut buf = vec![0u8; 0x10 + 0x40 + PASSIVE_STRIDE + ACTIVE_STRIDE];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_SKILLKIT_VERSION.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&35572i32.to_le_bytes());
        // Passives slot at body+0x18 -> off=0x40, sz=16
        buf[0x28..0x2C].copy_from_slice(&0x40u32.to_le_bytes());
        buf[0x2C..0x30].copy_from_slice(&(PASSIVE_STRIDE as u32).to_le_bytes());
        // Actives slot at body+0x28 -> off=0x50, sz=64
        buf[0x38..0x3C].copy_from_slice(&0x50u32.to_le_bytes());
        buf[0x3C..0x40].copy_from_slice(&(ACTIVE_STRIDE as u32).to_le_bytes());

        buf[0x50..0x54].copy_from_slice(&205133i32.to_le_bytes());
        buf[0x58..0x5C].copy_from_slice(&10i32.to_le_bytes());
        buf[0x60..0x64].copy_from_slice(&80263i32.to_le_bytes());
        buf[0x64..0x68].copy_from_slice(&0i32.to_le_bytes());
        buf[0x68..0x6C].copy_from_slice(&13i32.to_le_bytes());
        buf[0x6C..0x70].copy_from_slice(&3i32.to_le_bytes());

        let sk = SkillKit::parse(&buf).unwrap();
        assert_eq!(sk.sno_id, 35572);
        assert_eq!(sk.passives.len(), 1);
        assert_eq!(sk.passives[0].power_sno, 205133);
        assert_eq!(sk.actives.len(), 1);
        assert_eq!(sk.actives[0].power_sno, 80263);
        assert_eq!(sk.actives[0].unlock_level, 3);
        assert_eq!((sk.actives[0].category, sk.actives[0].skill_group), (0, 13));
        buf[0x3C..0x40].copy_from_slice(&63u32.to_le_bytes());
        assert!(SkillKit::parse(&buf).is_err());
    }
}
