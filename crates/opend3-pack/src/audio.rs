//! O(1) seekable audio archive `audio.od3aud` (`b"OD3AUD1\0"`, v1) storing packed
//! raw `FSB5` FADPCM SFX and `OggS` Vorbis BGM/voice streams extracted from `SoundBank`.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Seek, SeekFrom, Write};
use std::path::Path;

use game_kit_pack::binio::{BinReader, BinWriter};
use game_kit_pack::{PackError, Result};
use opend3_formats::casc::CascArchive;
use opend3_formats::soundbank::{sb_codec, SoundBank};
use opend3_formats::SnoGroup;

use crate::archive::read_at;

const OD3AUD_MAGIC: [u8; 8] = *b"OD3AUD1\0";
const OD3AUD_VERSION: u32 = 1;
const HEADER_SIZE: usize = 32;

pub const AUDIO_CODEC_FSB5: u8 = 1;
pub const AUDIO_CODEC_OGG: u8 = 2;
pub const AUDIO_CODEC_WAV: u8 = 3;

#[derive(Clone, Debug)]
pub struct AudioAsset {
    pub key: String,
    pub codec: u8,
    pub bytes: Vec<u8>,
}

pub fn write_audio_pack<P: AsRef<Path>>(path: P, assets: &[AudioAsset]) -> Result<u64> {
    if let Some(parent) = path.as_ref().parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut file = File::create(path.as_ref())?;
    file.write_all(&[0u8; HEADER_SIZE])?;
    let mut cur = HEADER_SIZE as u64;
    let mut index = BinWriter::with_capacity(assets.len() * 48);
    index.write_u32(assets.len() as u32);
    for a in assets {
        file.write_all(&a.bytes)?;
        let len = u32::try_from(a.bytes.len())
            .map_err(|_| PackError::InvalidData(format!("audio `{}` exceeds 4 GiB", a.key)))?;
        index.write_str(&a.key);
        index.write_u8(a.codec);
        index.write_u64(cur);
        index.write_u32(len);
        cur += len as u64;
    }
    let table_off = cur;
    let table = index.into_bytes();
    file.write_all(&table)?;
    cur += table.len() as u64;

    let mut hdr = BinWriter::with_capacity(HEADER_SIZE);
    hdr.write_bytes(&OD3AUD_MAGIC);
    hdr.write_u32(OD3AUD_VERSION);
    hdr.write_u32(assets.len() as u32);
    hdr.write_u64(table_off);
    hdr.write_u64(table.len() as u64);
    file.seek(SeekFrom::Start(0))?;
    file.write_all(hdr.as_bytes())?;
    file.flush()?;
    Ok(cur)
}

#[derive(Clone, Copy, Debug)]
pub struct AudioEntryMeta {
    pub codec: u8,
    pub offset: u64,
    pub len: u32,
}

pub struct AudioPack {
    file: File,
    #[cfg(not(unix))]
    lock: std::sync::Mutex<()>,
    index: HashMap<String, AudioEntryMeta>,
}

impl AudioPack {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let file = File::open(path.as_ref())?;
        let file_len = file.metadata()?.len();
        if file_len < HEADER_SIZE as u64 {
            return Err(PackError::InvalidData("truncated audio pack".into()));
        }
        let mut hdr = [0u8; HEADER_SIZE];
        read_at(&file, 0, &mut hdr)?;
        let mut hr = BinReader::new(&hdr);
        if hr.read_array::<8>()? != OD3AUD_MAGIC {
            return Err(PackError::InvalidData("bad audio pack magic".into()));
        }
        let ver = hr.read_u32()?;
        if ver != OD3AUD_VERSION {
            return Err(PackError::Unsupported(format!(
                "unsupported audio pack version {ver}"
            )));
        }
        let _count = hr.read_u32()?;
        let table_off = hr.read_u64()?;
        let table_len = hr.read_u64()?;
        if table_off < HEADER_SIZE as u64 || table_off + table_len > file_len {
            return Err(PackError::InvalidData(
                "audio pack table out of bounds".into(),
            ));
        }
        let mut buf = vec![0u8; table_len as usize];
        read_at(&file, table_off, &mut buf)?;
        let mut r = BinReader::new(&buf);
        let n = r.read_u32()? as usize;
        let mut index = HashMap::with_capacity(n);
        for _ in 0..n {
            let key = r.read_str()?;
            let codec = r.read_u8()?;
            let offset = r.read_u64()?;
            let len = r.read_u32()?;
            if offset < HEADER_SIZE as u64 || offset + (len as u64) > table_off {
                return Err(PackError::InvalidData(format!(
                    "audio `{key}` out of bounds"
                )));
            }
            index.insert(key, AudioEntryMeta { codec, offset, len });
        }
        Ok(Self {
            file,
            #[cfg(not(unix))]
            lock: std::sync::Mutex::new(()),
            index,
        })
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    pub fn keys(&self) -> Vec<String> {
        let mut out: Vec<String> = self.index.keys().cloned().collect();
        out.sort();
        out
    }

    pub fn read(&self, key: &str) -> Result<(u8, Vec<u8>)> {
        let meta = self
            .index
            .get(key)
            .ok_or_else(|| PackError::NotFound(format!("audio `{key}` not in pack")))?;
        let mut buf = vec![0u8; meta.len as usize];
        #[cfg(not(unix))]
        let _guard = self.lock.lock().unwrap();
        read_at(&self.file, meta.offset, &mut buf)?;
        Ok((meta.codec, buf))
    }
}

/// Collect a compact set of real SFX (`FSB5` FADPCM) and Act I BGM (`OggS`) from CASC.
pub fn collect_core_audio(arc: &CascArchive) -> Vec<AudioAsset> {
    // (logical_key, soundbank_name, ordered candidate substrings)
    let specs: &[(&str, &str, &[&str])] = &[
        (
            "sfx_cleave",
            "Skill_Barbarian",
            &["cleave", "bash", "frenzy"],
        ),
        (
            "sfx_whirlwind",
            "Skill_Barbarian",
            &["whirlwind_cast", "whirlwind_spin"],
        ),
        (
            "sfx_charge",
            "Skill_Barbarian",
            &["furiouscharge_cast", "furiouscharge_end"],
        ),
        (
            "sfx_hero_hit",
            "Barbarian_Male",
            &["gethit", "pain", "hurt", "grunt", "thundercry"],
        ),
        ("sfx_zombie_hit", "Monster_Zombie", &["gethit"]),
        ("sfx_zombie_death", "Monster_Zombie", &["death"]),
        (
            "sfx_skeleton_hit",
            "Monster_Skeleton",
            &["gethit", "hit", "attack"],
        ),
        ("sfx_skeleton_death", "Monster_Skeleton", &["death"]),
        ("sfx_gold", "UI", &["inv_newgold", "inv_gold", "gold"]),
        ("sfx_potion", "UI", &["inv_potion", "potion"]),
        ("sfx_item_drop", "UI", &["flippy", "interface_pointdrop"]),
        (
            "sfx_item_equip",
            "UI",
            &["inv_leatherarmor", "inv_ring", "interface_select"],
        ),
        (
            "sfx_legendary_drop",
            "UI",
            &[
                "halo_legendary_magic_3",
                "magic_3",
                "magic_1",
                "quest_update",
            ],
        ),
        (
            "sfx_goblin_giggle",
            "Monster_TreasureGoblin",
            &["throwportal_01", "use_portal_vocal_01", "gethit_01"],
        ),
        (
            "sfx_goblin_death",
            "Monster_TreasureGoblin",
            &["death_01", "death_02", "death"],
        ),
        ("sfx_level_up", "UI", &["levelup", "quest_accept"]),
        ("sfx_ui_open", "UI", &["windowopen", "interface_select"]),
        (
            "sfx_ui_click",
            "UI",
            &["interface_select", "interface_pointdrop"],
        ),
        (
            "sfx_quest_update",
            "UI",
            &["quest_update", "quest_accept", "magic_1"],
        ),
        (
            "sfx_quest_complete",
            "UI",
            &["quest_complete", "quest_accept", "levelup"],
        ),
        (
            "sfx_boss_roar",
            "Monster_SkeletonKing",
            &["laugh", "roar", "taunt", "summon", "attack"],
        ),
        (
            "sfx_boss_cleave",
            "Monster_SkeletonKing",
            &["cleave", "swing", "attack", "impact"],
        ),
        // Compact Act I Ogg Vorbis tracks (~0.7 MiB dungeon + ~1.8 MiB town) + streaming ambient loops
        (
            "bgm_cathedral",
            "Music_Act1_Int",
            &["cellar_d3_a1_int_01", "cellar_d3_a1_int"],
        ),
        (
            "bgm_tristram",
            "Music_Act1_Ext",
            &["tristramfields_d3_a1_ext_01", "oldtristram_d3_a1_ext_01"],
        ),
        (
            "amb_tristram",
            "PAmb_trOUT",
            &["cliffwind_loop", "cavern_loop", "waterfall_loop"],
        ),
        (
            "amb_dungeon",
            "PAmb_trDun",
            &["starhiss-02", "starhiss-03", "centerwheels"],
        ),
    ];

    let mut sb_cache: HashMap<&str, Option<(i32, SoundBank)>> = HashMap::new();
    let mut out = Vec::new();
    for &(key, sb_name, needles) in specs {
        let entry = sb_cache.entry(sb_name).or_insert_with(|| {
            let sid = arc.find_sno(SnoGroup::SoundBank as i32, sb_name)?;
            let raw = arc.read_sno_base(sid).ok()?;
            let sb = SoundBank::parse(&raw).ok()?;
            Some((sid, sb))
        });
        let Some((sid, sb)) = entry.as_ref() else {
            continue;
        };
        let mut chosen = None;
        'outer: for &needle in needles {
            let n = needle.to_ascii_lowercase();
            for e in &sb.entries {
                if e.encoded_bytes == 0 {
                    continue;
                }
                if !e.name.to_ascii_lowercase().contains(&n) {
                    continue;
                }
                if !arc.has_sub(*sid, e.index) {
                    continue;
                }
                if matches!(e.codec, sb_codec::FSB5 | sb_codec::OGG) {
                    chosen = Some(e);
                    break 'outer;
                }
            }
        }
        let Some(e) = chosen else {
            continue;
        };
        let Ok(bytes) = arc.read_sub(*sid, e.index) else {
            continue;
        };
        let codec = if bytes.starts_with(b"FSB5") {
            AUDIO_CODEC_FSB5
        } else if bytes.starts_with(b"OggS") {
            AUDIO_CODEC_OGG
        } else {
            continue;
        };
        out.push(AudioAsset {
            key: key.to_string(),
            codec,
            bytes,
        });
    }

    // Full Act I localized OggS voice lines (Rumford gate attack, Leah, Cain, Blacksmith, Skeleton King).
    let voices: &[(&str, i32, u32)] = &[
        ("voice_rumford_warn", 199149, 0), // D_Rumford_GateIntro2 (more undead!)
        ("voice_rumford_gate", 199149, 1), // D_Rumford_GateIntro2 (clear them first!)
        ("voice_rumford_open", 151105, 0), // D_Rumford_OpenGates (open the gates!)
        ("voice_rumford_star", 151089, 1), // D_Rumford_GateIntro (star hit old cathedral)
        ("voice_rumford_town", 151109, 0), // D_Tristram_RumfordConversation
        ("voice_leah_intro_0", 198543, 0), // D_Leah_CainRescueIntro_New line0
        ("voice_leah_intro_1", 198543, 2), // D_Leah_CainRescueIntro_New follow-up
        ("voice_leah_cainsroom", 202959, 0), // D_Leah_CainsRoom
        ("voice_leah_turnin", 202959, 1),  // D_Leah_CainsRoom line2
        ("voice_cain_greet", 81329, 0),    // D_A1C1CainIntro
        ("voice_cain_sk_quest", 96401, 0), // D_Cain_SkeletonKingQuest_Intro
        ("voice_cain_gasp", 81331, 0),     // D_A1C1SkeletonKingTauntCain
        ("voice_blacksmith_intro", 198295, 0), // D_BlacksmithIntro_New
        ("voice_blacksmith_tristram", 172466, 0), // D_Blacksmith_Tristram
        ("voice_sk_taunt", 81331, 1),      // D_A1C1SkeletonKingTauntCain
        ("voice_sk_intro", 137826, 0),     // D_A1SkeletonKingIntroFloat
        ("voice_sk_throne", 102506, 0),    // D_A1SkeletonKingThroneFloat
    ];
    for &(key, sbid, fid) in voices {
        if let Ok(bytes) = arc.read_sub(sbid, fid) {
            if bytes.starts_with(b"OggS") && bytes.len() <= 512 * 1024 {
                out.push(AudioAsset {
                    key: key.to_string(),
                    codec: AUDIO_CODEC_OGG,
                    bytes,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_pack_roundtrip() {
        let assets = vec![
            AudioAsset {
                key: "sfx_test".into(),
                codec: AUDIO_CODEC_FSB5,
                bytes: b"FSB5payload".to_vec(),
            },
            AudioAsset {
                key: "bgm_test".into(),
                codec: AUDIO_CODEC_OGG,
                bytes: b"OggSstream".to_vec(),
            },
        ];
        let tmp = std::env::temp_dir().join("opend3_audio_test.od3aud");
        write_audio_pack(&tmp, &assets).unwrap();
        let pack = AudioPack::open(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);
        assert_eq!(pack.len(), 2);
        assert_eq!(
            pack.read("sfx_test").unwrap(),
            (AUDIO_CODEC_FSB5, b"FSB5payload".to_vec())
        );
        assert_eq!(
            pack.read("bgm_test").unwrap(),
            (AUDIO_CODEC_OGG, b"OggSstream".to_vec())
        );
    }
}
