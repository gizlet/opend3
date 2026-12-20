//! Parser for SNO `MarkerSet` records (version 115).

use crate::actor::{scalar_tags, ScalarTag};
use crate::{read_f32, read_fixed_str, read_i32, read_sno_header, FormatError, Result, SerData};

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
    /// Raw tag map entries `(value_type, tag_id, raw_u32)`; `value_type` 1 = f32, 2/7 = SNO/int.
    pub tags: Vec<ScalarTag>,
}

/// Destination world SNO of a portal marker.
pub const TAG_DEST_WORLD: i32 = 0x80A02;
/// Destination start-location id (matches [`TAG_START_LOCATION_ID`] in the destination world).
pub const TAG_DEST_START_ID: i32 = 0x80A03;
/// Start-location id carried by `Start_Location_*` markers.
pub const TAG_START_LOCATION_ID: i32 = 0x80A04;
/// Destination level area SNO of a portal marker.
pub const TAG_DEST_LEVEL_AREA: i32 = 0x80A05;
/// Quest range gating the marker's spawn.
pub const TAG_QUEST_RANGE: i32 = 0x80100;

impl Marker {
    pub fn tag(&self, id: i32) -> Option<u32> {
        self.tags.iter().find(|t| t.1 == id).map(|t| t.2)
    }

    /// A tag holding a valid (non-negative, non-`-1`) SNO or integer.
    pub fn tag_sno(&self, id: i32) -> Option<i32> {
        self.tag(id).map(|v| v as i32).filter(|&v| v > 0)
    }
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
        if version != EXPECTED_MARKERSET_VERSION {
            return Err(FormatError::Unsupported(format!(
                "MarkerSet version {version}"
            )));
        }
        let ser = SerData::read(buf, 0x1C)?;
        let bytes = ser.slice(buf)?;
        if !bytes.len().is_multiple_of(MARKER_STRIDE)
            || (!bytes.is_empty() && (ser.offset < 0x14 || !ser.offset.is_multiple_of(4)))
        {
            return Err(FormatError::Invalid("invalid MarkerSet table".into()));
        }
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
            if ser_tags.offset < ser.offset.saturating_add(ser.size)
                || !ser_tags.offset.is_multiple_of(4)
            {
                return Err(FormatError::Invalid("invalid marker tag offset".into()));
            }
            let tags = scalar_tags(ser_tags.slice(buf)?)?;
            let scale = tags
                .iter()
                .find_map(|&(ty, id, value)| {
                    let scale = f32::from_bits(value);
                    (ty == 1 && id == TAG_MARKER_SCALE && scale > 0.01 && scale < 100.0)
                        .then_some(scale)
                })
                .unwrap_or(1.0);
            markers.push(Marker {
                name,
                marker_type,
                quat_xyzw,
                pos,
                sno_group,
                sno_id: target_sno,
                scale,
                tags,
            });
        }
        Ok(Self {
            version,
            sno_id,
            markers,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_tags_cannot_drop_a_placement_override() {
        const ROW: usize = 0x24;
        const MAP: usize = ROW + MARKER_STRIDE;
        let mut buf = vec![0u8; MAP];
        buf[..4].copy_from_slice(&crate::SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_MARKERSET_VERSION.to_le_bytes());
        buf[0x1c] = (ROW - 16) as u8;
        buf[0x20] = MARKER_STRIDE as u8;
        buf[ROW + 0xa8] = (MAP - 16) as u8;
        buf[ROW + 0xac] = 40;
        for word in [
            3,
            1,
            0x80000,
            1.5f32.to_bits(),
            5,
            0x8020e,
            7,
            2,
            0x82010,
            41,
        ] {
            buf.extend(word.to_le_bytes());
        }
        let set = MarkerSet::parse(&buf).unwrap();
        assert_eq!(set.markers[0].scale, 1.5);
        assert_eq!(set.markers[0].tag_sno(0x82010), Some(41));
        assert!(MarkerSet::parse(&buf[..buf.len() - 1]).is_err());
        for (at, value) in [
            (MAP, 2),
            (MAP, 4),
            (ROW + 0xac, 28),
            (ROW + 0xa8, 8),
            (0x20, 207),
            (4, 0),
        ] {
            let mut bad = buf.clone();
            bad[at] = value;
            assert!(MarkerSet::parse(&bad).is_err());
        }
    }
}
