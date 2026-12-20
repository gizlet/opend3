//! Parser for SNO `Monster` records (version 1492).

use crate::{read_f32, read_i32, read_sno_header, FormatError, Result};

pub const EXPECTED_MONSTER_VERSION: u32 = 1492;

#[derive(Clone, Debug)]
pub struct Monster {
    pub version: u32,
    pub sno_id: i32,
    pub actor_sno: i32,
    pub monster_type: i32,
    pub race: i32,
    pub aggro_radius: f32,
    pub leash_radius: f32,
    pub attack_range: f32,
    pub hp_scalar: f32,
    pub damage_scalar: f32,
    pub xp_scalar: f32,
    pub gold_scalar: f32,
}

impl Monster {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0xB8 {
            return Err(FormatError::Invalid("Monster SNO too short".into()));
        }
        Ok(Self {
            version,
            sno_id,
            actor_sno: read_i32(buf, 0x20)?,
            // Creature type, family and combat role occupy consecutive words. The
            // role at 0x30 is shared by unrelated families (e.g. ranged units).
            monster_type: read_i32(buf, 0x28)?,
            race: read_i32(buf, 0x2C)?,
            aggro_radius: clean_f32(read_f32(buf, 0x34)?, 30.0),
            leash_radius: clean_f32(read_f32(buf, 0x38)?, 80.0),
            attack_range: clean_f32(read_f32(buf, 0x3C)?, 5.0),
            hp_scalar: clean_f32(read_f32(buf, 0x64)?, 1.0),
            damage_scalar: clean_f32(read_f32(buf, 0xA8)?, 1.0),
            xp_scalar: clean_f32(read_f32(buf, 0xAC)?, 1.0),
            gold_scalar: clean_f32(read_f32(buf, 0xB0)?, 1.0),
        })
    }
}

#[inline]
fn clean_f32(v: f32, default: f32) -> f32 {
    if v.is_finite() && v > 0.0 {
        v
    } else {
        default
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn parses_synthetic_monster() {
        let mut buf = vec![0u8; 0x100];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_MONSTER_VERSION.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&26425i32.to_le_bytes());
        buf[0x20..0x24].copy_from_slice(&6644i32.to_le_bytes());
        buf[0x28..0x2C].copy_from_slice(&6i32.to_le_bytes());
        buf[0x2C..0x30].copy_from_slice(&9i32.to_le_bytes());
        buf[0x30..0x34].copy_from_slice(&4i32.to_le_bytes());
        buf[0x34..0x38].copy_from_slice(&12.0f32.to_le_bytes());
        buf[0x3C..0x40].copy_from_slice(&4.0f32.to_le_bytes());
        buf[0x64..0x68].copy_from_slice(&0.75f32.to_le_bytes());
        buf[0xA8..0xAC].copy_from_slice(&1.0f32.to_le_bytes());
        let m = Monster::parse(&buf).unwrap();
        assert_eq!(m.actor_sno, 6644);
        assert_eq!((m.monster_type, m.race), (6, 9));
        assert!((m.hp_scalar - 0.75).abs() < 1e-4);
        assert!((m.aggro_radius - 12.0).abs() < 1e-4);
    }
}
