//! Parsers for the 11 M5 visual, lighting, weather, animation-graph, and UI SNO groups:
//! `Anim2D (7)`, `Cloth (11)`, `EffectGroup (14)`, `Explosion (17)`, `Light (23)`,
//! `Particle (27)`, `Rope (32)`, `Trail (45)`, `UI (46)`, `Weather (47)`, `AnimTree (66)`.

use crate::{read_i32, read_sno_header, FormatError, Result, SerData};

#[derive(Clone, Debug)]
pub struct VfxRecord {
    pub version: u32,
    pub sno_id: i32,
    pub flags: i32,
    pub body_len: usize,
    pub section_count: usize,
    pub total_section_bytes: usize,
}

fn parse_vfx_generic(buf: &[u8], min_len: usize, label: &str) -> Result<VfxRecord> {
    let (version, sno_id) = read_sno_header(buf)?;
    if buf.len() < min_len {
        return Err(FormatError::Invalid(format!(
            "{label} SNO too short: {} < {min_len}",
            buf.len()
        )));
    }
    let body_len = buf.len() - 0x10;
    let flags = if buf.len() >= 0x20 {
        read_i32(buf, 0x10 + 0x0C)?
    } else {
        0
    };
    let scan_end = body_len.min(0x180).saturating_sub(8);
    let mut section_count = 0usize;
    let mut total_section_bytes = 0usize;
    for rel in (0x18usize..=scan_end).step_by(8) {
        let ser = SerData::read(buf, 0x10 + rel)?;
        if ser.offset >= 0x40
            && ser.size > 0
            && (ser.offset as usize)
                .checked_add(ser.size as usize)
                .is_some_and(|end| end <= body_len)
        {
            section_count += 1;
            total_section_bytes += ser.size as usize;
        }
    }
    Ok(VfxRecord {
        version,
        sno_id,
        flags,
        body_len,
        section_count,
        total_section_bytes,
    })
}

pub fn parse_anim2d(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x20, "Anim2D")
}

pub fn parse_cloth(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x40, "Cloth")
}

pub fn parse_effect_group(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x40, "EffectGroup")
}

pub fn parse_explosion(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x40, "Explosion")
}

pub fn parse_light(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x100, "Light")
}

pub fn parse_particle(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x100, "Particle")
}

pub fn parse_rope(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x100, "Rope")
}

pub fn parse_trail(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x100, "Trail")
}

pub fn parse_ui(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x100, "UI")
}

pub fn parse_weather(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x80, "Weather")
}

pub fn parse_anim_tree(buf: &[u8]) -> Result<VfxRecord> {
    parse_vfx_generic(buf, 0x20, "AnimTree")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn parses_synthetic_vfx_records() {
        let mut buf = vec![0u8; 0x200];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&180u32.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&1543i32.to_le_bytes());
        buf[0x10 + 0x20..0x10 + 0x24].copy_from_slice(&0x100u32.to_le_bytes());
        buf[0x10 + 0x24..0x10 + 0x28].copy_from_slice(&0x40u32.to_le_bytes());
        let p = parse_particle(&buf).unwrap();
        assert_eq!(p.sno_id, 1543);
        assert_eq!(p.section_count, 1);
        assert!(parse_light(&buf).is_ok());
        assert!(parse_weather(&buf).is_ok());
        assert!(parse_anim_tree(&buf[..0x20]).is_ok());
    }
}
