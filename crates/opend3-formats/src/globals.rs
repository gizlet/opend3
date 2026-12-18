//! Parser for the SNO `Globals` record (group 21, version 237).

use crate::{read_sno_header, FormatError, Result, SerData};

pub const EXPECTED_GLOBALS_VERSION: u32 = 237;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GlobalsSection {
    pub field_offset: u16,
    pub data_offset: u32,
    pub data_size: u32,
}

#[derive(Clone, Debug)]
pub struct Globals {
    pub version: u32,
    pub sno_id: i32,
    pub sections: Vec<GlobalsSection>,
    pub total_payload_bytes: usize,
}

impl Globals {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x10 + 0x120 {
            return Err(FormatError::Invalid("Globals SNO too short".into()));
        }
        let body_len = buf.len() - 0x10;
        let mut sections = Vec::new();
        let mut total_payload_bytes = 0usize;
        for rel in (0x10usize..0x120).step_by(8) {
            let ser = SerData::read(buf, 0x10 + rel)?;
            if ser.offset >= 0x120
                && ser.size > 0
                && (ser.offset as usize)
                    .checked_add(ser.size as usize)
                    .is_some_and(|end| end <= body_len)
            {
                total_payload_bytes += ser.size as usize;
                sections.push(GlobalsSection {
                    field_offset: rel as u16,
                    data_offset: ser.offset,
                    data_size: ser.size,
                });
            }
        }
        Ok(Self {
            version,
            sno_id,
            sections,
            total_payload_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn parses_globals_sections() {
        let mut buf = vec![0u8; 0x10 + 0x200];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_GLOBALS_VERSION.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&19767i32.to_le_bytes());
        buf[0x10 + 0x30..0x10 + 0x34].copy_from_slice(&0x140u32.to_le_bytes());
        buf[0x10 + 0x34..0x10 + 0x38].copy_from_slice(&0x80u32.to_le_bytes());

        let g = Globals::parse(&buf).unwrap();
        assert_eq!(g.sno_id, 19767);
        assert_eq!(g.sections.len(), 1);
        assert_eq!(g.total_payload_bytes, 0x80);
    }
}
