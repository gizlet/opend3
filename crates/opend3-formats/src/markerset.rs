//! Parser for SNO `MarkerSet` records (version 115).

use crate::{
    read_f32, read_fixed_str, read_i32, read_sno_header, read_u32, FormatError, Result, SerData,
};

pub const EXPECTED_MARKERSET_VERSION: u32 = 115;
const MARKER_STRIDE: usize = 208;
const TAG_MARKER_SCALE: i32 = 0x80000;

#[derive(Clone, Debug)]
pub struct Marker {
    pub name: String,
    pub marker_type: i32,
    pub quat_xyzw: [f32; 4],
    pub pos: [f32; 3],
    pub sno_group: i32,
    pub sno_id: i32,
    pub scale: f32,
}

#[derive(Clone, Debug)]
pub struct MarkerSet {
    pub version: u32,
    pub sno_id: i32,
    pub markers: Vec<Marker>,
}

impl MarkerSet {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x24 {
            return Err(FormatError::Invalid("MarkerSet SNO too short".into()));
        }
        let ser = SerData::read(buf, 0x1C)?;
        let bytes = ser.slice(buf)?;
        let count = bytes.len() / MARKER_STRIDE;
        let mut markers = Vec::with_capacity(count);
        for i in 0..count {
            let p = i * MARKER_STRIDE;
            let name = read_fixed_str(bytes, p, 128)?;
            let marker_type = read_i32(bytes, p + 0x80)?;
            let quat_xyzw = [
                read_f32(bytes, p + 0x84)?,
                read_f32(bytes, p + 0x88)?,
                read_f32(bytes, p + 0x8C)?,
                read_f32(bytes, p + 0x90)?,
            ];
            let pos = [
                read_f32(bytes, p + 0x94)?,
                read_f32(bytes, p + 0x98)?,
                read_f32(bytes, p + 0x9C)?,
            ];
            let sno_group = read_i32(bytes, p + 0xA0)?;
            let target_sno = read_i32(bytes, p + 0xA4)?;
            let ser_tags = SerData::read(bytes, p + 0xA8)?;
            let mut scale = 1.0f32;
            if let Ok(tbytes) = ser_tags.slice(buf) {
                if tbytes.len() >= 4 {
                    let tcnt = read_u32(tbytes, 0)? as usize;
                    let max_t = tcnt.min((tbytes.len() - 4) / 12);
                    for j in 0..max_t {
                        let tp = 4 + j * 12;
                        let tag_type = read_i32(tbytes, tp)?;
                        let tag_id = read_i32(tbytes, tp + 4)?;
                        if tag_type == 1 && tag_id == TAG_MARKER_SCALE {
                            let s = read_f32(tbytes, tp + 8)?;
                            if s.is_finite() && s > 0.01 && s < 100.0 {
                                scale = s;
                            }
                        }
                    }
                }
            }
            markers.push(Marker {
                name,
                marker_type,
                quat_xyzw,
                pos,
                sno_group,
                sno_id: target_sno,
                scale,
            });
        }
        Ok(Self {
            version,
            sno_id,
            markers,
        })
    }
}
