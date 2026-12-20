//! Parser for SNO `Power` records (group 29, version 1712) and their variable-length `TagMap`s.

use crate::{
    read_f32, read_fixed_str, read_i32, read_sno_header, read_u32, FormatError, Result, SerData,
};

pub const EXPECTED_POWER_VERSION: u32 = 1712;

#[derive(Clone, Debug, PartialEq)]
pub enum TagValue {
    Int(i32),
    Float(f32),
    Sno(i32),
    Gbid(i32),
    Formula { text: String, bytecode_len: u32 },
    Raw { tag_type: u32, raw: u32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct TagEntry {
    pub id: u32,
    pub value: TagValue,
}

#[derive(Clone, Debug)]
pub struct Power {
    pub version: u32,
    pub sno_id: i32,
    pub name: String,
    pub icon_normal: i32,
    pub icon_mouseover: i32,
    pub icon_inactive: i32,
    /// Inferred v1712 resource selector. The fixed field precedes variable tag data.
    pub secondary_resource: Option<bool>,
    pub general_tags: Vec<TagEntry>,
    pub rune_tags: [Vec<TagEntry>; 5],
    pub extra_tag_count: usize,
}

fn resource_selector(buf: &[u8], version: u32, tags: usize) -> Option<bool> {
    if version != EXPECTED_POWER_VERSION || tags < 0x330 {
        return None;
    }
    match read_i32(buf, 0x10 + 0x32c).ok()? {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

impl Power {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x10 + 0x110 {
            return Err(FormatError::Invalid("Power SNO too short".into()));
        }
        let name = read_fixed_str(buf, 0x10 + 0x0C, 64)?;
        let general = SerData::read(buf, 0x10 + 0x60)?;
        let secondary_resource = resource_selector(buf, version, general.offset as usize);
        let general_slice = general.slice(buf)?;
        let general_tags = parse_tagmap(general_slice)?;

        let mut extra_tag_count = 0usize;
        if let Ok(ser) = SerData::read(buf, 0x10 + 0x50) {
            if let Ok(sub) = ser.slice(buf) {
                if sub.len() >= 4 {
                    extra_tag_count += read_u32(sub, 0)? as usize;
                }
            }
        }
        let mut rune_tags: [Vec<TagEntry>; 5] = std::array::from_fn(|_| Vec::new());
        for (idx, rel) in [0x70usize, 0x80, 0x88, 0x90, 0x98].into_iter().enumerate() {
            if let Ok(ser) = SerData::read(buf, 0x10 + rel) {
                if let Ok(sub) = ser.slice(buf) {
                    if sub.len() >= 4 {
                        extra_tag_count += read_u32(sub, 0)? as usize;
                        if let Ok(parsed) = parse_tagmap(sub) {
                            rune_tags[idx] = parsed;
                        }
                    }
                }
            }
        }

        let icon_normal = read_i32(buf, 0x10 + 0x100)?;
        let icon_mouseover = read_i32(buf, 0x10 + 0x104)?;
        let icon_inactive = read_i32(buf, 0x10 + 0x108)?;

        Ok(Self {
            version,
            sno_id,
            name,
            icon_normal,
            icon_mouseover,
            icon_inactive,
            secondary_resource,
            general_tags,
            rune_tags,
            extra_tag_count,
        })
    }

    /// Collect all non-empty inline formula strings from `general_tags`.
    pub fn formulas(&self) -> Vec<(u32, &str)> {
        self.general_tags
            .iter()
            .filter_map(|t| match &t.value {
                TagValue::Formula { text, .. } if !text.trim().is_empty() => {
                    Some((t.id, text.as_str()))
                }
                _ => None,
            })
            .collect()
    }

    /// Extract up to `N` finite numeric scalar values (`SF_*` floats) from `general_tags`.
    pub fn script_scalars(&self) -> [f32; 8] {
        let mut out = [0.0f32; 8];
        let mut k = 0usize;
        for t in &self.general_tags {
            if k >= out.len() {
                break;
            }
            if let TagValue::Float(v) = t.value {
                if v.is_finite() && v > 0.0 && v < 10_000.0 {
                    out[k] = v;
                    k += 1;
                }
            }
        }
        out
    }

    pub fn formula_count(&self) -> usize {
        self.general_tags
            .iter()
            .filter(|t| matches!(t.value, TagValue::Formula { .. }))
            .count()
    }

    pub fn find_i32(&self, id: u32) -> Option<i32> {
        self.general_tags
            .iter()
            .find_map(|t| match (&t.value, t.id) {
                (TagValue::Int(v) | TagValue::Sno(v) | TagValue::Gbid(v), tid) if tid == id => {
                    Some(*v)
                }
                _ => None,
            })
    }

    pub fn find_f32(&self, id: u32) -> Option<f32> {
        self.general_tags
            .iter()
            .find_map(|t| match (&t.value, t.id) {
                (TagValue::Float(v), tid) if tid == id => Some(*v),
                _ => None,
            })
    }

    pub fn find_formula(&self, id: u32) -> Option<&str> {
        self.general_tags
            .iter()
            .find_map(|t| match (&t.value, t.id) {
                (TagValue::Formula { text, .. }, tid) if tid == id => Some(text.as_str()),
                _ => None,
            })
    }
}

/// Parse a serialized variable-length SNO `TagMap` (types `0..=5`, including inline `Formula`).
pub fn parse_tagmap(sub: &[u8]) -> Result<Vec<TagEntry>> {
    if sub.is_empty() {
        return Ok(Vec::new());
    }
    let count = read_u32(sub, 0)? as usize;
    // Every entry has a type, an ID and at least one payload word. A partial
    // count must fail too, or a damaged map can appear to be an empty power.
    if count > (sub.len() - 4) / 12 {
        return Err(FormatError::Invalid(format!(
            "TagMap count {count} exceeds buffer size {}",
            sub.len()
        )));
    }
    let mut entries = Vec::with_capacity(count);
    let mut pos = 4usize;
    for _ in 0..count {
        if pos + 8 > sub.len() {
            return Err(FormatError::Invalid(
                "TagMap truncated before header".into(),
            ));
        }
        let tag_type = read_u32(sub, pos)?;
        let id = read_u32(sub, pos + 4)?;
        pos += 8;
        let value = match tag_type {
            0 => {
                let v = read_i32(sub, pos)?;
                pos += 4;
                TagValue::Int(v)
            }
            1 => {
                let v = read_f32(sub, pos)?;
                pos += 4;
                TagValue::Float(v)
            }
            2 => {
                let v = read_i32(sub, pos)?;
                pos += 4;
                TagValue::Sno(v)
            }
            3 => {
                let v = read_i32(sub, pos)?;
                pos += 4;
                TagValue::Gbid(v)
            }
            4 => {
                if pos + 32 > sub.len() {
                    return Err(FormatError::Invalid(
                        "TagMap formula header truncated".into(),
                    ));
                }
                let str_len = read_u32(sub, pos + 20)? as usize;
                let code_len = read_u32(sub, pos + 28)?;
                pos += 32;
                let str_aligned = (str_len.saturating_add(3)) & !3;
                let code_aligned = ((code_len as usize).saturating_add(3)) & !3;
                let str_end = pos.saturating_add(str_len);
                let next = pos.saturating_add(str_aligned).saturating_add(code_aligned);
                if next > sub.len() || str_end > sub.len() {
                    return Err(FormatError::Invalid(
                        "TagMap formula payload truncated".into(),
                    ));
                }
                let raw = &sub[pos..str_end];
                let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                let text = String::from_utf8_lossy(&raw[..end]).into_owned();
                pos = next;
                TagValue::Formula {
                    text,
                    bytecode_len: code_len,
                }
            }
            other => {
                let raw = read_u32(sub, pos)?;
                pos += 4;
                TagValue::Raw {
                    tag_type: other,
                    raw,
                }
            }
        };
        entries.push(TagEntry { id, value });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_requires_a_known_header_and_boolean_word() {
        let mut buf = [0u8; 0x340];
        let v = EXPECTED_POWER_VERSION;
        assert_eq!(resource_selector(&buf, v, 0x464), Some(false));
        buf[0x33c] = 1;
        assert_eq!(resource_selector(&buf, v, 0x464), Some(true));
        assert_eq!(resource_selector(&buf, v, 0x32c), None);
        assert_eq!(resource_selector(&buf[..0x33f], v, 0x464), None);
        assert_eq!(resource_selector(&buf, v + 1, 0x464), None);
        buf[0x33c] = 2;
        assert_eq!(resource_selector(&buf, v, 0x464), None);
    }

    #[test]
    fn rejects_partial_counts_and_truncated_tag_values() {
        assert_eq!(parse_tagmap(&[]).unwrap(), Vec::new());
        assert!(parse_tagmap(&[1, 0, 0]).is_err());
        let mut map = vec![0u8; 12];
        map[0] = 1;
        assert!(parse_tagmap(&map).is_err());
        map[4] = 4;
        map.resize(44, 0);
        map[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_tagmap(&map).is_err());
    }

    #[test]
    fn parses_tagmap_with_inline_formula() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&2u32.to_le_bytes()); // count
                                                    // Entry 0: int tag
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0x502C2u32.to_le_bytes());
        buf.extend_from_slice(&7i32.to_le_bytes());
        // Entry 1: formula tag
        buf.extend_from_slice(&4u32.to_le_bytes());
        buf.extend_from_slice(&0x41310u32.to_le_bytes());
        buf.extend_from_slice(&[0u8; 20]);
        buf.extend_from_slice(&11u32.to_le_bytes()); // str_len ("SF_4 + 0.5\0")
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&8u32.to_le_bytes()); // code_len
        buf.extend_from_slice(b"SF_4 + 0.5\0\0");
        buf.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);

        let tags = parse_tagmap(&buf).unwrap();
        assert_eq!(tags.len(), 2);
        assert_eq!(tags[0].value, TagValue::Int(7));
        assert_eq!(
            tags[1].value,
            TagValue::Formula {
                text: "SF_4 + 0.5".into(),
                bytecode_len: 8
            }
        );
    }
}
