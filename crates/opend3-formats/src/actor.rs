//! Parser for SNO `Actor` records (version 282).

use crate::{read_i32, read_sno_header, FormatError, Result};

pub const EXPECTED_ACTOR_VERSION: u32 = 282;

#[derive(Clone, Debug)]
pub struct Actor {
    pub version: u32,
    pub sno_id: i32,
    pub actor_type: i32,
    pub appearance_sno: i32,
    pub phys_mesh_sno: i32,
    pub anim_set_sno: i32,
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
        })
    }
}
