//! Parsers for SNO `Conversation` (group 12, v99), `Lore` (group 59, v17),
//! and `BossEncounter` (group 64, v26).

use crate::{read_i32, read_sno_header, FormatError, Result, SerData};

pub const EXPECTED_CONVERSATION_VERSION: u32 = 99;
pub const EXPECTED_LORE_VERSION: u32 = 17;
pub const EXPECTED_BOSS_ENCOUNTER_VERSION: u32 = 26;

#[derive(Clone, Debug)]
pub struct Conversation {
    pub version: u32,
    pub sno_id: i32,
    pub conv_type: i32,
    pub flags: i32,
    pub act_sno: i32,
    pub node_bytes: usize,
}

impl Conversation {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x10 + 0xD0 {
            return Err(FormatError::Invalid("Conversation SNO too short".into()));
        }
        let conv_type = read_i32(buf, 0x10 + 0x0C)?;
        let flags = read_i32(buf, 0x10 + 0x10)?;
        let act_sno = read_i32(buf, 0x10 + 0x14)?;
        let node_bytes = SerData::read(buf, 0x10 + 0xC8)
            .and_then(|s| s.slice(buf))
            .map_or(0, |b| b.len());
        Ok(Self {
            version,
            sno_id,
            conv_type,
            flags,
            act_sno,
            node_bytes,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lore {
    pub version: u32,
    pub sno_id: i32,
    pub category: i32,
    pub min_level: i32,
    pub conversation_sno: i32,
}

impl Lore {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x10 + 0x20 {
            return Err(FormatError::Invalid("Lore SNO too short".into()));
        }
        Ok(Self {
            version,
            sno_id,
            category: read_i32(buf, 0x10 + 0x10)?,
            min_level: read_i32(buf, 0x10 + 0x14)?,
            conversation_sno: read_i32(buf, 0x10 + 0x1C)?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BossEncounter {
    pub version: u32,
    pub sno_id: i32,
    pub flags: i32,
    pub player_count: i32,
    pub world_sno: i32,
    pub quest_sno: i32,
}

impl BossEncounter {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x10 + 0x40 {
            return Err(FormatError::Invalid("BossEncounter SNO too short".into()));
        }
        Ok(Self {
            version,
            sno_id,
            flags: read_i32(buf, 0x10 + 0x0C)?,
            player_count: read_i32(buf, 0x10 + 0x20)?,
            world_sno: read_i32(buf, 0x10 + 0x28)?,
            quest_sno: read_i32(buf, 0x10 + 0x30)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn parses_synthetic_lore_conv_boss() {
        let mut lbuf = vec![0u8; 52];
        lbuf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        lbuf[4..8].copy_from_slice(&EXPECTED_LORE_VERSION.to_le_bytes());
        lbuf[0x10..0x14].copy_from_slice(&211570i32.to_le_bytes());
        lbuf[0x10 + 0x1C..0x10 + 0x20].copy_from_slice(&207624i32.to_le_bytes());
        let lore = Lore::parse(&lbuf).unwrap();
        assert_eq!(lore.conversation_sno, 207624);

        let mut cbuf = vec![0u8; 0x100];
        cbuf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        cbuf[4..8].copy_from_slice(&EXPECTED_CONVERSATION_VERSION.to_le_bytes());
        cbuf[0x10..0x14].copy_from_slice(&17667i32.to_le_bytes());
        assert_eq!(Conversation::parse(&cbuf).unwrap().sno_id, 17667);

        let mut bbuf = vec![0u8; 132];
        bbuf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        bbuf[4..8].copy_from_slice(&EXPECTED_BOSS_ENCOUNTER_VERSION.to_le_bytes());
        bbuf[0x10..0x14].copy_from_slice(&159592i32.to_le_bytes());
        assert_eq!(BossEncounter::parse(&bbuf).unwrap().sno_id, 159592);
    }
}
