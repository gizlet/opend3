//! Pure-Rust, read-only parsers for CASC containers and SNO records used by `opend3`.
//!
//! No copyrighted data, proprietary binaries, or decryption keys are included here.
//! All SNO serialized offsets (`SerData`) are relative to byte `0x10` (immediately
//! after the 16-byte `0xDEADBEEF` file header).

pub mod act;
pub mod actor;
pub mod anim;
pub mod animset;
pub mod appearance;
pub mod audit;
pub mod casc;
pub mod conversation;
pub mod gamebalance;
pub mod globals;
pub mod markerset;
pub mod monster;
pub mod power;
pub mod quest;
pub mod scene;
pub mod skillkit;
pub mod soundbank;
pub mod stringlist;
pub mod texture;
pub mod vfx;
pub mod world_data;

use std::fmt;

pub const SNO_MAGIC: u32 = 0xDEAD_BEEF;
pub const SNO_FILE_HEADER_SIZE: usize = 0x10;
pub const NAV_CELL_SIZE: f32 = 2.5;

#[derive(Debug)]
pub enum FormatError {
    Io(std::io::Error),
    Invalid(String),
    NotFound(String),
    Unsupported(String),
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O error: {e}"),
            Self::Invalid(msg) => write!(f, "invalid format: {msg}"),
            Self::NotFound(msg) => write!(f, "not found: {msg}"),
            Self::Unsupported(msg) => write!(f, "unsupported format: {msg}"),
        }
    }
}

impl std::error::Error for FormatError {}

impl From<std::io::Error> for FormatError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<game_kit_pack::PackError> for FormatError {
    fn from(e: game_kit_pack::PackError) -> Self {
        Self::Invalid(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, FormatError>;

/// Known SNO group numeric IDs from `CoreTOC.dat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(i32)]
pub enum SnoGroup {
    Actor = 1,
    Adventure = 2,
    AmbientSound = 5,
    Anim = 6,
    Anim2D = 7,
    AnimSet = 8,
    Appearance = 9,
    Hero = 10,
    Cloth = 11,
    Conversation = 12,
    ConversationList = 13,
    EffectGroup = 14,
    Encounter = 15,
    Explosion = 17,
    FlagSet = 18,
    Font = 19,
    GameBalance = 20,
    Globals = 21,
    LevelArea = 22,
    Light = 23,
    MarkerSet = 24,
    Monster = 25,
    Observer = 26,
    Particle = 27,
    Physics = 28,
    Power = 29,
    Quest = 31,
    Rope = 32,
    Scene = 33,
    SceneGroup = 34,
    ShaderMap = 36,
    Shaders = 37,
    Shakes = 38,
    SkillKit = 39,
    Sound = 40,
    SoundBank = 41,
    StringList = 42,
    Surface = 43,
    Textures = 44,
    Trail = 45,
    Ui = 46,
    Weather = 47,
    Worlds = 48,
    Recipe = 49,
    Condition = 51,
    TreasureClass = 52,
    Account = 53,
    Act = 56,
    Material = 57,
    QuestRange = 58,
    Lore = 59,
    Reverb = 60,
    PhysMesh = 61,
    Music = 62,
    Tutorial = 63,
    BossEncounter = 64,
    AnimTree = 66,
    MaterialValue = 67,
}

impl SnoGroup {
    pub fn name_from_id(id: i32) -> &'static str {
        match id {
            1 => "Actor",
            2 => "Adventure",
            5 => "AmbientSound",
            6 => "Anim",
            7 => "Anim2D",
            8 => "AnimSet",
            9 => "Appearance",
            10 => "Hero",
            11 => "Cloth",
            12 => "Conversation",
            13 => "ConversationList",
            14 => "EffectGroup",
            15 => "Encounter",
            17 => "Explosion",
            18 => "FlagSet",
            19 => "Font",
            20 => "GameBalance",
            21 => "Globals",
            22 => "LevelArea",
            23 => "Light",
            24 => "MarkerSet",
            25 => "Monster",
            26 => "Observer",
            27 => "Particle",
            28 => "Physics",
            29 => "Power",
            31 => "Quest",
            32 => "Rope",
            33 => "Scene",
            34 => "SceneGroup",
            36 => "ShaderMap",
            37 => "Shaders",
            38 => "Shakes",
            39 => "SkillKit",
            40 => "Sound",
            41 => "SoundBank",
            42 => "StringList",
            43 => "Surface",
            44 => "Textures",
            45 => "Trail",
            46 => "UI",
            47 => "Weather",
            48 => "Worlds",
            49 => "Recipe",
            51 => "Condition",
            52 => "TreasureClass",
            53 => "Account",
            56 => "Act",
            57 => "Material",
            58 => "QuestRange",
            59 => "Lore",
            60 => "Reverb",
            61 => "PhysMesh",
            62 => "Music",
            63 => "Tutorial",
            64 => "BossEncounter",
            66 => "AnimTree",
            67 => "MaterialValue",
            _ => "Unknown",
        }
    }

    pub fn id_from_name(name: &str) -> Option<i32> {
        let lower = name.to_ascii_lowercase();
        for id in 1..=69 {
            let n = Self::name_from_id(id);
            if n != "Unknown" && n.to_ascii_lowercase() == lower {
                return Some(id);
            }
        }
        None
    }
}

/// Serialized slice reference inside an SNO file (offset is relative to `0x10`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SerData {
    pub offset: u32,
    pub size: u32,
}

impl SerData {
    pub fn read(buf: &[u8], pos: usize) -> Result<Self> {
        Ok(Self {
            offset: read_u32(buf, pos)?,
            size: read_u32(buf, pos + 4)?,
        })
    }

    /// Resolve the slice inside `buf`, adding the 16-byte SNO file header offset.
    pub fn slice(self, buf: &[u8]) -> Result<&[u8]> {
        if self.size == 0 {
            return Ok(&[]);
        }
        let start = SNO_FILE_HEADER_SIZE
            .checked_add(self.offset as usize)
            .ok_or_else(|| FormatError::Invalid("SerData offset overflow".into()))?;
        let end = start
            .checked_add(self.size as usize)
            .ok_or_else(|| FormatError::Invalid("SerData end overflow".into()))?;
        if end > buf.len() {
            return Err(FormatError::Invalid(format!(
                "SerData out of bounds: {start}..{end} > {}",
                buf.len()
            )));
        }
        Ok(&buf[start..end])
    }
}

/// Validate the 32-byte common SNO prefix (`0xDEADBEEF`, format version, `sno_id`).
pub fn read_sno_header(buf: &[u8]) -> Result<(u32, i32)> {
    if buf.len() < 0x20 {
        return Err(FormatError::Invalid(format!(
            "SNO buffer too short: {} bytes",
            buf.len()
        )));
    }
    let magic = read_u32(buf, 0)?;
    if magic != SNO_MAGIC {
        return Err(FormatError::Invalid(format!(
            "bad SNO magic: 0x{magic:08x} (expected 0x{SNO_MAGIC:08x})"
        )));
    }
    let version = read_u32(buf, 4)?;
    let sno_id = read_i32(buf, 0x10)?;
    Ok((version, sno_id))
}

#[inline]
pub fn read_u16(buf: &[u8], pos: usize) -> Result<u16> {
    let b = buf
        .get(pos..pos + 2)
        .ok_or_else(|| FormatError::Invalid(format!("EOF reading u16 at 0x{pos:x}")))?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

#[inline]
pub fn read_i16(buf: &[u8], pos: usize) -> Result<i16> {
    Ok(read_u16(buf, pos)? as i16)
}

#[inline]
pub fn read_u32(buf: &[u8], pos: usize) -> Result<u32> {
    let b = buf
        .get(pos..pos + 4)
        .ok_or_else(|| FormatError::Invalid(format!("EOF reading u32 at 0x{pos:x}")))?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

#[inline]
pub fn read_u64(buf: &[u8], pos: usize) -> Result<u64> {
    let b = buf
        .get(pos..pos + 8)
        .ok_or_else(|| FormatError::Invalid(format!("EOF reading u64 at 0x{pos:x}")))?;
    Ok(u64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

#[inline]
pub fn read_i32(buf: &[u8], pos: usize) -> Result<i32> {
    Ok(read_u32(buf, pos)? as i32)
}

#[inline]
pub fn read_f32(buf: &[u8], pos: usize) -> Result<f32> {
    Ok(f32::from_bits(read_u32(buf, pos)?))
}

#[inline]
pub fn read_u32_be(buf: &[u8], pos: usize) -> Result<u32> {
    let b = buf
        .get(pos..pos + 4)
        .ok_or_else(|| FormatError::Invalid(format!("EOF reading be u32 at 0x{pos:x}")))?;
    Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

#[inline]
pub fn read_u16_be(buf: &[u8], pos: usize) -> Result<u16> {
    let b = buf
        .get(pos..pos + 2)
        .ok_or_else(|| FormatError::Invalid(format!("EOF reading be u16 at 0x{pos:x}")))?;
    Ok(u16::from_be_bytes([b[0], b[1]]))
}

/// Read a NUL-terminated UTF-8 string from a fixed-width field.
pub fn read_fixed_str(buf: &[u8], pos: usize, max_len: usize) -> Result<String> {
    let slice = buf
        .get(pos..pos + max_len)
        .ok_or_else(|| FormatError::Invalid(format!("EOF reading string at 0x{pos:x}")))?;
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    Ok(String::from_utf8_lossy(&slice[..end]).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ser_data_resolves_relative_to_0x10() {
        let mut buf = vec![0u8; 0x30];
        buf[0x20..0x24].copy_from_slice(b"TEST");
        let ser = SerData {
            offset: 0x10,
            size: 4,
        };
        assert_eq!(ser.slice(&buf).unwrap(), b"TEST");
        assert!(SerData {
            offset: 0x20,
            size: 1
        }
        .slice(&buf)
        .is_err());
        assert_eq!(SerData { offset: 0, size: 0 }.slice(&buf).unwrap(), b"");
    }

    #[test]
    fn sno_header_validates_magic() {
        let mut buf = vec![0u8; 0x20];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&260u32.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&12742i32.to_le_bytes());
        assert_eq!(read_sno_header(&buf).unwrap(), (260, 12742));
        buf[0] = 0;
        assert!(read_sno_header(&buf).is_err());
    }
}
