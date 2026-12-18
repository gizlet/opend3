//! Parser for SNO `StringList` records (version 45).

use std::collections::HashMap;

use crate::{read_sno_header, FormatError, Result, SerData};

pub const EXPECTED_STRINGLIST_VERSION: u32 = 45;
const ENTRY_STRIDE: usize = 40;

#[derive(Clone, Debug)]
pub struct StringEntry {
    pub key: String,
    pub value: String,
}

#[derive(Clone, Debug)]
pub struct StringList {
    pub version: u32,
    pub sno_id: i32,
    pub entries: Vec<StringEntry>,
}

impl StringList {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x30 {
            return Err(FormatError::Invalid("StringList SNO too short".into()));
        }
        let ser = SerData::read(buf, 0x28)?;
        let bytes = ser.slice(buf)?;
        let count = bytes.len() / ENTRY_STRIDE;
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let p = i * ENTRY_STRIDE;
            let ser_k = SerData::read(bytes, p + 8)?;
            let ser_v = SerData::read(bytes, p + 24)?;
            let kb = ser_k.slice(buf).unwrap_or(&[]);
            let vb = ser_v.slice(buf).unwrap_or(&[]);
            let key = trim_nul(kb);
            let value = trim_nul(vb);
            entries.push(StringEntry { key, value });
        }
        Ok(Self {
            version,
            sno_id,
            entries,
        })
    }

    pub fn to_map(&self) -> HashMap<String, String> {
        self.entries
            .iter()
            .map(|e| (e.key.to_ascii_lowercase(), e.value.clone()))
            .collect()
    }
}

fn trim_nul(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}
