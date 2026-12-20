//! Parser for SNO `Actor` records (version 282).

use crate::{read_i32, read_sno_header, read_u32, FormatError, Result, SerData};

pub const EXPECTED_ACTOR_VERSION: u32 = 282;

/// Fixed-size TagMap entry `(value_type, tag_id, raw_value)`.
pub type ScalarTag = (i32, i32, u32);

/// Actor v282 and MarkerSet v115 both use scalar tag maps. Never keep a
/// partial prefix, which could lose a placement override or a second target.
pub(crate) fn scalar_tags(data: &[u8]) -> Result<Vec<ScalarTag>> {
    let count = read_u32(data, 0)? as usize;
    let (rows, tail) = data[4..].as_chunks::<12>();
    if !tail.is_empty() || rows.len() != count {
        return Err(FormatError::Invalid(
            "inconsistent scalar TagMap size".into(),
        ));
    }
    let mut tags = Vec::with_capacity(count);
    for row in rows {
        let ty = read_i32(row, 0)?;
        let id = read_i32(row, 4)?;
        if !matches!(ty, 0..=3 | 5 | 7) {
            return Err(FormatError::Unsupported(format!(
                "non-scalar tag type {ty}"
            )));
        }
        tags.push((ty, id, read_u32(row, 8)?));
    }
    Ok(tags)
}

pub mod actor_type {
    pub const MONSTER: i32 = 1;
    pub const GIZMO: i32 = 2;
    pub const CLIENT_EFFECT: i32 = 3;
    pub const SERVER_PROP: i32 = 4;
    pub const ENVIRONMENT: i32 = 5;
    pub const CRITTER: i32 = 6;
    pub const PLAYER: i32 = 7;
    pub const ITEM: i32 = 8;
}

#[derive(Clone, Debug)]
pub struct Actor {
    pub version: u32,
    pub sno_id: i32,
    pub actor_type: i32,
    pub appearance_sno: i32,
    pub phys_mesh_sno: i32,
    pub anim_set_sno: i32,
    pub monster_sno: i32,
}

impl Actor {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x80 {
            return Err(FormatError::Invalid("Actor SNO too short".into()));
        }
        Ok(Self {
            version,
            sno_id,
            actor_type: read_i32(buf, 0x20)?,
            appearance_sno: read_i32(buf, 0x24)?,
            phys_mesh_sno: read_i32(buf, 0x28)?,
            anim_set_sno: read_i32(buf, 0x78)?,
            monster_sno: read_i32(buf, 0x7C)?,
        })
    }

    /// Read the placement properties on demand. Other consumers need only
    /// the fixed record and can still inspect an actor with a broken TagMap.
    pub fn parse_with_tags(buf: &[u8]) -> Result<(Self, Vec<ScalarTag>)> {
        let actor = Self::parse(buf)?;
        if actor.version != EXPECTED_ACTOR_VERSION {
            return Err(FormatError::Unsupported(format!(
                "Actor version {}",
                actor.version
            )));
        }
        let table = SerData::read(buf, 0x68)?;
        if table.offset < 0x70 || !table.offset.is_multiple_of(4) {
            return Err(FormatError::Invalid("invalid Actor tag offset".into()));
        }
        Ok((actor, scalar_tags(table.slice(buf)?)?))
    }

    #[inline]
    pub fn is_monster(&self) -> bool {
        self.actor_type == actor_type::MONSTER
    }

    #[inline]
    pub fn is_item(&self) -> bool {
        self.actor_type == actor_type::ITEM
    }

    #[inline]
    pub fn is_gizmo(&self) -> bool {
        self.actor_type == actor_type::GIZMO
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalar_maps_preserve_types_and_reject_incomplete_rows() {
        let mut data = Vec::new();
        for word in [2, 0, 0x10035, 3, 2, 0x1ff30, 71u32] {
            data.extend(word.to_le_bytes());
        }
        assert_eq!(
            scalar_tags(&data).unwrap(),
            [(0, 0x10035, 3), (2, 0x1ff30, 71)]
        );
        for end in 0..data.len() {
            assert!(scalar_tags(&data[..end]).is_err());
        }
        data[0] = 1;
        assert!(scalar_tags(&data).is_err());
        data[0] = 2;
        data[4] = 4;
        assert!(scalar_tags(&data).is_err());
    }

    #[test]
    fn placement_map_is_versioned_and_separate_from_the_fixed_record() {
        let mut buf = [0u8; 0x84];
        buf[..4].copy_from_slice(&crate::SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_ACTOR_VERSION.to_le_bytes());
        buf[0x68] = 0x70;
        buf[0x6c] = 4;
        assert!(Actor::parse_with_tags(&buf).unwrap().1.is_empty());
        for (at, value) in [(0x68, 0x60), (0x68, 0x71), (0x6c, 16), (4, 0)] {
            let mut invalid = buf;
            invalid[at] = value;
            assert!(Actor::parse_with_tags(&invalid).is_err());
            assert!(Actor::parse(&invalid).is_ok());
        }
    }
}
