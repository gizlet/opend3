//! Parser for SNO `Actor` records (version 282).

use crate::{read_i32, read_sno_header, FormatError, Result};

pub const EXPECTED_ACTOR_VERSION: u32 = 282;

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
