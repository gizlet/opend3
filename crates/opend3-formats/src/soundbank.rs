//! Parsers for SNO `SoundBank` (v41), `Sound` (v67), and a pure-Rust `FSB5` FADPCM decoder.
//!
//! In Diablo III CASC archives, `SoundBank` sub-entries `(sno_id, entry_index)` are either
//! raw Ogg Vorbis (`OggS`, codec 3 — music & localized voice lines) or `FSB5` v1 containers
//! carrying FMOD FADPCM (`mode = 16`, codec 7 — sound effects).

use crate::{
    read_fixed_str, read_i16, read_i32, read_sno_header, read_u32, read_u64, FormatError, Result,
    SerData,
};

pub const EXPECTED_SOUNDBANK_VERSION: u32 = 41;
pub const EXPECTED_SOUND_VERSION: u32 = 67;

const SB_ENTRY_STRIDE: usize = 160;
const SOUND_PERM_STRIDE: usize = 0xC0;

pub mod sb_codec {
    pub const OGG: u32 = 3;
    pub const FSB5: u32 = 7;
}

#[derive(Clone, Debug)]
pub struct SoundBankEntry {
    pub index: u32,
    pub name: String,
    pub codec: u32,
    pub pcm_bytes: u32,
    pub encoded_bytes: u32,
}

#[derive(Clone, Debug)]
pub struct SoundBank {
    pub version: u32,
    pub sno_id: i32,
    pub entries: Vec<SoundBankEntry>,
}

impl SoundBank {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x40 {
            return Err(FormatError::Invalid("SoundBank SNO too short".into()));
        }
        let ser = SerData::read(buf, 0x10 + 0x0C)?;
        let data = ser.slice(buf)?;
        let count = data.len() / SB_ENTRY_STRIDE;
        let mut entries = Vec::with_capacity(count);
        for (i, chunk) in data.as_chunks::<SB_ENTRY_STRIDE>().0.iter().enumerate() {
            entries.push(SoundBankEntry {
                index: i as u32,
                name: read_fixed_str(chunk, 0, 128)?,
                codec: read_u32(chunk, 0x88)?,
                pcm_bytes: read_u32(chunk, 0x98)?,
                encoded_bytes: read_u32(chunk, 0x9C)?,
            });
        }
        Ok(Self {
            version,
            sno_id,
            entries,
        })
    }

    pub fn find_entry(&self, name: &str) -> Option<&SoundBankEntry> {
        self.entries
            .iter()
            .find(|e| e.name.eq_ignore_ascii_case(name))
    }

    pub fn find_contains(&self, needle: &str) -> Option<&SoundBankEntry> {
        let n = needle.to_ascii_lowercase();
        self.entries
            .iter()
            .find(|e| e.encoded_bytes > 0 && e.name.to_ascii_lowercase().contains(&n))
    }
}

#[derive(Clone, Debug)]
pub struct SoundPermutation {
    pub soundbank_sno: i32,
    pub sample_name: String,
}

#[derive(Clone, Debug)]
pub struct Sound {
    pub version: u32,
    pub sno_id: i32,
    pub permutations: Vec<SoundPermutation>,
}

impl Sound {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x60 {
            return Err(FormatError::Invalid("Sound SNO too short".into()));
        }
        let ser = SerData::read(buf, 0x10 + 0x44)?;
        let mut permutations = Vec::new();
        if ser.size > 0 && (ser.size as usize) >= SOUND_PERM_STRIDE {
            let data = ser.slice(buf)?;
            for chunk in data.as_chunks::<SOUND_PERM_STRIDE>().0 {
                let soundbank_sno = read_i32(chunk, 0)?;
                let sample_name = read_fixed_str(chunk, 4, 128)?;
                if soundbank_sno > 0 && !sample_name.is_empty() {
                    permutations.push(SoundPermutation {
                        soundbank_sno,
                        sample_name,
                    });
                }
            }
        }
        Ok(Self {
            version,
            sno_id,
            permutations,
        })
    }
}

#[derive(Clone, Debug)]
pub struct DecodedPcm {
    pub sample_rate: u32,
    pub channels: u16,
    pub samples: Vec<i16>,
}

impl DecodedPcm {
    pub fn rms(&self) -> f32 {
        if self.samples.is_empty() {
            return 0.0;
        }
        let sum: f64 = self
            .samples
            .iter()
            .map(|&s| {
                let f = s as f64 / 32768.0;
                f * f
            })
            .sum();
        (sum / self.samples.len() as f64).sqrt() as f32
    }
}

const FSB5_FREQ_TABLE: [u32; 10] = [
    4000, 8000, 11000, 11025, 16000, 22050, 24000, 32000, 44100, 48000,
];

/// Fixed-point 2nd-order linear prediction coefficients (scaled by 64) for FMOD FADPCM.
const FADPCM_COEFS: [(i32, i32); 8] = [
    (0, 0),
    (60, 0),
    (122, 60),
    (115, 52),
    (98, 55),
    (0, 0),
    (0, 0),
    (0, 0),
];

const FADPCM_FRAME_BYTES: usize = 140;
const FADPCM_FRAME_SAMPLES: usize = 256;

/// Decode the first sample of an `FSB5` container (FADPCM mode 16, PCM8 mode 1, or PCM16 mode 2).
pub fn decode_fsb5_to_pcm_i16(buf: &[u8]) -> Result<DecodedPcm> {
    if buf.len() < 60 || &buf[0..4] != b"FSB5" {
        return Err(FormatError::Invalid("not an FSB5 buffer".into()));
    }
    let version = read_u32(buf, 4)?;
    let hdr_size = match version {
        0 => 64usize,
        1 => 60usize,
        other => {
            return Err(FormatError::Unsupported(format!(
                "unsupported FSB5 version {other}"
            )));
        }
    };
    let num_samples = read_u32(buf, 8)? as usize;
    let sh_size = read_u32(buf, 12)? as usize;
    let nt_size = read_u32(buf, 16)? as usize;
    let data_size = read_u32(buf, 20)? as usize;
    let mode = read_u32(buf, 24)?;
    if num_samples == 0 {
        return Err(FormatError::Invalid("FSB5 contains 0 samples".into()));
    }
    let data_start = hdr_size
        .checked_add(sh_size)
        .and_then(|v| v.checked_add(nt_size))
        .ok_or_else(|| FormatError::Invalid("FSB5 header size overflow".into()))?;
    if data_start > buf.len() || hdr_size + 8 > buf.len() {
        return Err(FormatError::Invalid("truncated FSB5 sample header".into()));
    }

    let sh0 = read_u64(buf, hdr_size)?;
    let mut has_extra = (sh0 & 1) != 0;
    let freq_idx = ((sh0 >> 1) & 0x0F) as usize;
    let mut sample_rate = FSB5_FREQ_TABLE.get(freq_idx).copied().unwrap_or(44100);
    let mut channels: u16 = if ((sh0 >> 5) & 1) != 0 { 2 } else { 1 };
    let data_off = (((sh0 >> 6) & 0x0FFF_FFFF) as usize) * 32;
    let sample_count = (sh0 >> 34) as usize;

    let mut pos = hdr_size + 8;
    while has_extra && pos + 4 <= hdr_size + sh_size {
        let meta = read_u32(buf, pos)?;
        pos += 4;
        has_extra = (meta & 1) != 0;
        let chunk_len = ((meta >> 1) & 0x00FF_FFFF) as usize;
        let chunk_type = (meta >> 25) & 0x7F;
        if pos + chunk_len > hdr_size + sh_size {
            break;
        }
        match chunk_type {
            1 if chunk_len >= 1 => channels = (buf[pos] as u16).max(1),
            2 if chunk_len >= 4 => sample_rate = read_u32(buf, pos)?.max(4000),
            _ => {}
        }
        pos += chunk_len;
    }

    let payload_start = data_start
        .checked_add(data_off)
        .ok_or_else(|| FormatError::Invalid("FSB5 data offset overflow".into()))?;
    let payload_end = data_start.saturating_add(data_size).min(buf.len());
    if payload_start > payload_end {
        return Err(FormatError::Invalid("FSB5 payload out of bounds".into()));
    }
    let payload = &buf[payload_start..payload_end];
    let ch_count = channels as usize;

    let samples = match mode {
        1 => payload
            .iter()
            .take(sample_count.saturating_mul(ch_count))
            .map(|&b| ((b as i16) - 128) << 8)
            .collect(),
        2 => {
            let n = sample_count.saturating_mul(ch_count).min(payload.len() / 2);
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                out.push(read_i16(payload, i * 2)?);
            }
            out
        }
        16 => decode_fadpcm(payload, ch_count, sample_count),
        other => {
            return Err(FormatError::Unsupported(format!(
                "unsupported FSB5 codec mode {other}"
            )));
        }
    };

    Ok(DecodedPcm {
        sample_rate,
        channels,
        samples,
    })
}

fn decode_fadpcm(payload: &[u8], channels: usize, target_frames: usize) -> Vec<i16> {
    let ch = channels.max(1);
    let block_stride = FADPCM_FRAME_BYTES * ch;
    let total_blocks = payload.len() / block_stride;
    let max_samples_per_ch = if target_frames > 0 {
        target_frames.min(total_blocks * FADPCM_FRAME_SAMPLES)
    } else {
        total_blocks * FADPCM_FRAME_SAMPLES
    };
    let mut out = vec![0i16; max_samples_per_ch * ch];
    for bi in 0..total_blocks {
        let base_sample = bi * FADPCM_FRAME_SAMPLES;
        if base_sample >= max_samples_per_ch {
            break;
        }
        let valid = (max_samples_per_ch - base_sample).min(FADPCM_FRAME_SAMPLES);
        for c in 0..ch {
            let off = bi * block_stride + c * FADPCM_FRAME_BYTES;
            let frame = &payload[off..off + FADPCM_FRAME_BYTES];
            let coefs = u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
            let shifts = u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]);
            let mut hist1 = i16::from_le_bytes([frame[8], frame[9]]) as i32;
            let mut hist2 = i16::from_le_bytes([frame[10], frame[11]]) as i32;
            let mut written = 0usize;
            for i in 0..8 {
                let idx = (((coefs >> (i * 4)) & 0x0F) % 7) as usize;
                let shift = 22 - ((shifts >> (i * 4)) & 0x0F) as i32;
                let (c1, c2) = FADPCM_COEFS[idx];
                for j in 0..4 {
                    let wp = 12 + i * 16 + j * 4;
                    let word = u32::from_le_bytes([
                        frame[wp],
                        frame[wp + 1],
                        frame[wp + 2],
                        frame[wp + 3],
                    ]);
                    for k in 0..8 {
                        let nib = ((word >> (k * 4)) & 0x0F) as i32;
                        let residual = nib.wrapping_shl(28) >> shift.clamp(0, 31);
                        let s = ((residual - hist2 * c2 + hist1 * c1) >> 6).clamp(-32768, 32767);
                        if written < valid {
                            out[(base_sample + written) * ch + c] = s as i16;
                        }
                        written += 1;
                        hist2 = hist1;
                        hist1 = s;
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn decodes_synthetic_fsb5_fadpcm_frame() {
        let mut buf = vec![0u8; 60 + 8 + FADPCM_FRAME_BYTES];
        buf[0..4].copy_from_slice(b"FSB5");
        buf[4..8].copy_from_slice(&1u32.to_le_bytes()); // version 1
        buf[8..12].copy_from_slice(&1u32.to_le_bytes()); // 1 sample
        buf[12..16].copy_from_slice(&8u32.to_le_bytes()); // sh_size
        buf[16..20].copy_from_slice(&0u32.to_le_bytes()); // nt_size
        buf[20..24].copy_from_slice(&(FADPCM_FRAME_BYTES as u32).to_le_bytes());
        buf[24..28].copy_from_slice(&16u32.to_le_bytes()); // FADPCM
                                                           // freq_idx = 8 (44100), mono, 256 samples
        let sh0: u64 = (8u64 << 1) | (256u64 << 34);
        buf[60..68].copy_from_slice(&sh0.to_le_bytes());
        // Frame: coef=0 (pure PCM residual), shift=8, hist1=hist2=0, alternating +4/-4 nibbles
        let frame = &mut buf[68..];
        frame[4..8].copy_from_slice(&0x8888_8888u32.to_le_bytes());
        for b in &mut frame[12..] {
            *b = 0xC4; // low nibble +4, high nibble -4
        }
        let pcm = decode_fsb5_to_pcm_i16(&buf).unwrap();
        assert_eq!(pcm.sample_rate, 44100);
        assert_eq!(pcm.channels, 1);
        assert_eq!(pcm.samples.len(), 256);
        assert_eq!(pcm.samples[0], 1024);
        assert_eq!(pcm.samples[1], -1024);
        assert!(pcm.rms() > 0.01);
    }

    #[test]
    fn parses_synthetic_soundbank() {
        let mut buf = vec![0u8; 0x50 + SB_ENTRY_STRIDE];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_SOUNDBANK_VERSION.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&2087i32.to_le_bytes());
        buf[0x1C..0x20].copy_from_slice(&0x40u32.to_le_bytes());
        buf[0x20..0x24].copy_from_slice(&(SB_ENTRY_STRIDE as u32).to_le_bytes());
        let e = &mut buf[0x50..];
        e[..9].copy_from_slice(b"test_clip");
        e[0x88..0x8C].copy_from_slice(&sb_codec::FSB5.to_le_bytes());
        e[0x9C..0xA0].copy_from_slice(&208u32.to_le_bytes());
        let sb = SoundBank::parse(&buf).unwrap();
        assert_eq!(sb.entries.len(), 1);
        assert_eq!(sb.find_entry("TEST_CLIP").unwrap().encoded_bytes, 208);
    }
}
