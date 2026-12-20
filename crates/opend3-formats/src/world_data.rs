//! Parsers for M6 world, orchestration, encounter, camera-shake, and recipe SNO groups:
//! `Adventure (2)`, `Encounter (15)`, `LevelArea (22)`, `SceneGroup (34)`, `Shakes (38)`,
//! `Worlds (48)`, `Recipe (49)`, `Condition (51)`, `Act (56)`.
//!
//! Also provides cardinal exit-bitmask helpers matching D3's dungeon `Scene` naming
//! convention (`N`/`E`/`S`/`W` where `South = +X`, `East = +Y`).

use crate::{read_f32, read_i32, read_sno_header, FormatError, Result, SerData};

/// Cardinal exit bitmask constants (matching `South -> +X`, `East -> +Y`).
pub const EXIT_N: u8 = 1 << 0; // -X (North)
pub const EXIT_E: u8 = 1 << 1; // +Y (East)
pub const EXIT_S: u8 = 1 << 2; // +X (South)
pub const EXIT_W: u8 = 1 << 3; // -Y (West)

#[inline]
pub const fn opposite_exit(bit: u8) -> u8 {
    match bit {
        EXIT_N => EXIT_S,
        EXIT_E => EXIT_W,
        EXIT_S => EXIT_N,
        EXIT_W => EXIT_E,
        _ => 0,
    }
}

/// Grid step `(dx_south, dy_east)` for one cardinal exit bit.
#[inline]
pub const fn exit_delta(bit: u8) -> (i32, i32) {
    match bit {
        EXIT_N => (-1, 0),
        EXIT_E => (0, 1),
        EXIT_S => (1, 0),
        EXIT_W => (0, -1),
        _ => (0, 0),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneRole {
    Entrance,
    Exit,
    DeadEnd,
    Hall,
    Normal,
    Filler,
}

/// Parse the cardinal exit bitmask (`EXIT_N | EXIT_E | EXIT_S | EXIT_W`) from a D3 dungeon
/// `Scene` name such as `trDun_Cath_NEW_01` or `trDun_Crypt_E_Dead_End_01`.
/// Returns `0` when no cardinal-exit token is present.
pub fn parse_scene_exit_mask(name: &str) -> u8 {
    for tok in name.split('_') {
        if tok.is_empty() || tok.len() > 4 {
            continue;
        }
        if tok
            .bytes()
            .all(|b| matches!(b.to_ascii_uppercase(), b'N' | b'E' | b'S' | b'W'))
        {
            let mut mask = 0u8;
            for b in tok.bytes() {
                match b.to_ascii_uppercase() {
                    b'N' => mask |= EXIT_N,
                    b'E' => mask |= EXIT_E,
                    b'S' => mask |= EXIT_S,
                    b'W' => mask |= EXIT_W,
                    _ => {}
                }
            }
            if mask != 0 {
                return mask;
            }
        }
    }
    0
}

/// Classify a D3 dungeon `Scene` tile name into its structural DRLG role.
pub fn classify_scene_role(name: &str) -> SceneRole {
    let low = name.to_ascii_lowercase();
    if low.contains("filler") {
        SceneRole::Filler
    } else if low.contains("entrance") {
        SceneRole::Entrance
    } else if low.contains("exit") {
        SceneRole::Exit
    } else if low.contains("dead_end") || low.contains("deadend") {
        SceneRole::DeadEnd
    } else if low.contains("hall") {
        SceneRole::Hall
    } else {
        SceneRole::Normal
    }
}

fn scan_sections(buf: &[u8], start_rel: usize, max_rel: usize) -> (usize, usize) {
    let body_len = buf.len().saturating_sub(0x10);
    let scan_end = body_len.min(max_rel).saturating_sub(8);
    if start_rel > scan_end {
        return (0, 0);
    }
    let mut count = 0usize;
    let mut total = 0usize;
    for rel in (start_rel..=scan_end).step_by(8) {
        if let Ok(ser) = SerData::read(buf, 0x10 + rel) {
            if ser.offset >= 0x20
                && ser.size > 0
                && (ser.offset as usize)
                    .checked_add(ser.size as usize)
                    .is_some_and(|end| end <= body_len)
            {
                count += 1;
                total += ser.size as usize;
            }
        }
    }
    (count, total)
}

#[derive(Clone, Debug)]
pub struct WorldDataRecord {
    pub version: u32,
    pub sno_id: i32,
    pub flags: i32,
    pub body_len: usize,
    pub section_count: usize,
    pub total_section_bytes: usize,
}

fn parse_generic(buf: &[u8], min_len: usize, label: &str) -> Result<WorldDataRecord> {
    let (version, sno_id) = read_sno_header(buf)?;
    if buf.len() < min_len {
        return Err(FormatError::Invalid(format!(
            "{label} SNO too short: {} < {min_len}",
            buf.len()
        )));
    }
    let flags = if buf.len() >= 0x20 {
        read_i32(buf, 0x1C)?
    } else {
        0
    };
    let (section_count, total_section_bytes) = scan_sections(buf, 0x10, 0x180);
    Ok(WorldDataRecord {
        version,
        sno_id,
        flags,
        body_len: buf.len() - 0x10,
        section_count,
        total_section_bytes,
    })
}

/// Parsed `Worlds` (group 48) record.
#[derive(Clone, Debug)]
pub struct WorldRecord {
    pub version: u32,
    pub sno_id: i32,
    pub is_generated: bool,
    pub flags: i32,
    pub body_len: usize,
    pub section_count: usize,
    /// `Music` SNO (group 62) or `-1`.
    pub music_sno: i32,
    /// `AmbientSound` SNO (group 5) or `-1`.
    pub ambient_sno: i32,
    /// `Reverb` SNO (group 60) or `-1`.
    pub reverb_sno: i32,
    /// `Weather` SNO (group 47) or `-1`.
    pub weather_sno: i32,
    /// World-level `MarkerSet` SNO (group 24) or `-1`.
    pub marker_set_sno: i32,
}

impl WorldRecord {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let base = parse_generic(buf, 0x20, "Worlds")?;
        let is_generated =
            (base.flags & 1) != 0 || (buf.len() >= 0x24 && read_i32(buf, 0x20).unwrap_or(0) != 0);
        let at = |p: usize| -> i32 {
            if buf.len() >= p + 4 {
                read_i32(buf, p).unwrap_or(-1)
            } else {
                -1
            }
        };
        Ok(Self {
            version: base.version,
            sno_id: base.sno_id,
            is_generated,
            flags: base.flags,
            body_len: base.body_len,
            section_count: base.section_count,
            music_sno: at(0x98),
            ambient_sno: at(0xA8),
            reverb_sno: at(0xAC),
            weather_sno: at(0xB0),
            marker_set_sno: at(0xC8),
        })
    }
}

/// Parsed `Act` (group 56) record (e.g. `A1`..`A5`, `OpenWorld`).
#[derive(Clone, Debug)]
pub struct ActRecord {
    pub version: u32,
    pub sno_id: i32,
    pub flags: i32,
    pub body_len: usize,
    pub section_count: usize,
    pub total_section_bytes: usize,
}

impl ActRecord {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let base = parse_generic(buf, 0x20, "Act")?;
        Ok(Self {
            version: base.version,
            sno_id: base.sno_id,
            flags: base.flags,
            body_len: base.body_len,
            section_count: base.section_count,
            total_section_bytes: base.total_section_bytes,
        })
    }
}

/// Parsed `Encounter` (group 15) spawn entry `(actor_sno, weight)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EncounterOption {
    pub actor_sno: i32,
    pub weight: f32,
}

/// Parsed `Encounter` (group 15) record.
#[derive(Clone, Debug)]
pub struct EncounterRecord {
    pub version: u32,
    pub sno_id: i32,
    pub fallback_actor_sno: i32,
    pub options: Vec<EncounterOption>,
}

impl EncounterRecord {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x20 {
            return Err(FormatError::Invalid("Encounter SNO too short".into()));
        }
        let fallback_actor_sno = read_i32(buf, 0x1C)?;
        let mut options = Vec::new();
        // Scan header for a valid SerData pointing at 16-byte/24-byte weighted spawn options.
        let body_len = buf.len() - 0x10;
        for rel in (0x10usize..=body_len.min(0x40).saturating_sub(8)).step_by(8) {
            if let Ok(ser) = SerData::read(buf, 0x10 + rel) {
                if ser.offset >= 0x20 && ser.size >= 8 && ser.size % 4 == 0 {
                    if let Ok(slice) = ser.slice(buf) {
                        let count = (slice.len() / 12).min(32);
                        for i in 0..count {
                            let chunk = &slice[i * 12..(i + 1) * 12];
                            let actor = read_i32(chunk, 0).unwrap_or(-1);
                            let weight = read_i32(chunk, 4).unwrap_or(0) as f32;
                            if actor > 0 && actor < 2_000_000 && weight > 0.0 {
                                options.push(EncounterOption {
                                    actor_sno: actor,
                                    weight,
                                });
                            }
                        }
                        if !options.is_empty() {
                            break;
                        }
                    }
                }
            }
        }
        Ok(Self {
            version,
            sno_id,
            fallback_actor_sno,
            options,
        })
    }
}

/// Parsed `Shakes` (group 38) camera-shake descriptor (used by M7 combat feel).
#[derive(Clone, Debug)]
pub struct ShakeRecord {
    pub version: u32,
    pub sno_id: i32,
    pub duration: f32,
    pub amplitude: f32,
    pub frequency: f32,
}

impl ShakeRecord {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x20 {
            return Err(FormatError::Invalid("Shakes SNO too short".into()));
        }
        let duration = if buf.len() >= 0x24 {
            read_f32(buf, 0x20).unwrap_or(0.0)
        } else {
            0.0
        };
        let amplitude = if buf.len() >= 0x2C {
            read_f32(buf, 0x28).unwrap_or(0.0)
        } else {
            0.0
        };
        let frequency = if buf.len() >= 0x30 {
            read_f32(buf, 0x2C).unwrap_or(0.0)
        } else {
            0.0
        };
        Ok(Self {
            version,
            sno_id,
            duration: if duration.is_finite() { duration } else { 0.0 },
            amplitude: if amplitude.is_finite() {
                amplitude
            } else {
                0.0
            },
            frequency: if frequency.is_finite() {
                frequency
            } else {
                0.0
            },
        })
    }
}

/// `LevelArea` flag: no combat (town, inn, house interiors).
pub const LEVEL_AREA_SAFE: i32 = 0x2;
/// `LevelArea` flag: act hub (vendors, stash, waypoint home).
pub const LEVEL_AREA_HUB: i32 = 0x10;

/// Parsed `LevelArea` (group 22) record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LevelAreaRecord {
    pub sno_id: i32,
    pub flags: i32,
    /// Enclosing level area (`-1` when none).
    pub parent_sno: i32,
    pub parent2_sno: i32,
}

impl LevelAreaRecord {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (_, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x28 {
            return Err(FormatError::Invalid("LevelArea SNO too short".into()));
        }
        Ok(Self {
            sno_id,
            flags: read_i32(buf, 0x1C)?,
            parent_sno: read_i32(buf, 0x20)?,
            parent2_sno: read_i32(buf, 0x24)?,
        })
    }

    pub fn is_safe(&self) -> bool {
        self.flags & LEVEL_AREA_SAFE != 0
    }

    pub fn is_hub(&self) -> bool {
        self.flags & LEVEL_AREA_HUB != 0
    }
}

pub fn parse_level_area(buf: &[u8]) -> Result<WorldDataRecord> {
    parse_generic(buf, 0x20, "LevelArea")
}

pub fn parse_scene_group(buf: &[u8]) -> Result<WorldDataRecord> {
    parse_generic(buf, 0x20, "SceneGroup")
}

pub fn parse_condition(buf: &[u8]) -> Result<WorldDataRecord> {
    parse_generic(buf, 0x20, "Condition")
}

pub fn parse_adventure(buf: &[u8]) -> Result<WorldDataRecord> {
    parse_generic(buf, 0x20, "Adventure")
}

pub fn parse_recipe(buf: &[u8]) -> Result<WorldDataRecord> {
    parse_generic(buf, 0x20, "Recipe")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn parses_scene_exits_and_roles() {
        assert_eq!(
            parse_scene_exit_mask("trDun_Cath_NEW_01"),
            EXIT_N | EXIT_E | EXIT_W
        );
        assert_eq!(
            parse_scene_exit_mask("trDun_Crypt_NSEW_02"),
            EXIT_N | EXIT_S | EXIT_E | EXIT_W
        );
        assert_eq!(parse_scene_exit_mask("trDun_Cath_E_Dead_End_01"), EXIT_E);
        assert_eq!(parse_scene_exit_mask("trDun_Cath_01_Filler"), 0);
        assert_eq!(
            classify_scene_role("trDun_Cath_EW_Entrance_01"),
            SceneRole::Entrance
        );
        assert_eq!(
            classify_scene_role("trDun_Cath_NE_Exit_01"),
            SceneRole::Exit
        );
        assert_eq!(
            classify_scene_role("trDun_Cath_E_Dead_End_01"),
            SceneRole::DeadEnd
        );
        assert_eq!(
            classify_scene_role("trDun_Cath_EW_Hall_01"),
            SceneRole::Hall
        );
        assert_eq!(
            classify_scene_role("trDun_Cath_01_Filler"),
            SceneRole::Filler
        );
        assert_eq!(classify_scene_role("trDun_Cath_NE_01"), SceneRole::Normal);
    }

    #[test]
    fn parses_synthetic_world_records() {
        let mut buf = vec![0u8; 0x80];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&250u32.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&50579i32.to_le_bytes());
        assert_eq!(WorldRecord::parse(&buf).unwrap().sno_id, 50579);
        assert!(ActRecord::parse(&buf).is_ok());
        assert!(parse_level_area(&buf).is_ok());
        buf[0x1C..0x20].copy_from_slice(&18i32.to_le_bytes());
        buf[0x20..0x24].copy_from_slice(&(-1i32).to_le_bytes());
        let la = LevelAreaRecord::parse(&buf).unwrap();
        assert!(la.is_safe() && la.is_hub());
        assert_eq!(la.parent_sno, -1);
        assert!(parse_scene_group(&buf).is_ok());
        assert!(parse_condition(&buf).is_ok());
        assert!(parse_adventure(&buf).is_ok());
        assert!(parse_recipe(&buf).is_ok());
        assert!(EncounterRecord::parse(&buf).is_ok());
        assert!(ShakeRecord::parse(&buf).is_ok());
    }
}
