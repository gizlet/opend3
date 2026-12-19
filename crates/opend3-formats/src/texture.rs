//! Parser for SNO `Textures` records (version 47).

use game_kit_pack::dds::{decode_dds, DecodedTexture};

use crate::{read_f32, read_sno_header, read_u32, FormatError, Result, SerData};

pub const EXPECTED_TEXTURE_VERSION: u32 = 47;
const MAX_MIPS: usize = 64;
const TEX_FRAME_STRIDE: usize = 80;
const TEX_FRAMES_COUNT_OFF: usize = 0x218;
const TEX_FRAMES_SER_OFF: usize = 0x21c;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexFormat {
    Bgra8,
    Bgr565,
    A8,
    Dxt1,
    Dxt1a,
    Dxt3,
    Dxt5,
    Unsupported(u32),
}

impl TexFormat {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::Bgra8,
            4 => Self::Bgr565,
            7 => Self::A8,
            9 => Self::Dxt1,
            10 => Self::Dxt1a,
            11 => Self::Dxt3,
            12 => Self::Dxt5,
            other => Self::Unsupported(other),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TextureMipInfo {
    pub width: u32,
    pub height: u32,
    pub data: SerData,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TexFrame {
    pub name: String,
    pub u0: f32,
    pub v0: f32,
    pub u1: f32,
    pub v1: f32,
}

#[derive(Clone, Debug)]
pub struct TextureHeader {
    pub version: u32,
    pub sno_id: i32,
    pub format: TexFormat,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub face_count: u32,
    pub mips: Vec<TextureMipInfo>,
    pub frames: Vec<TexFrame>,
}

impl TextureHeader {
    pub fn parse(buf: &[u8]) -> Result<Self> {
        let (version, sno_id) = read_sno_header(buf)?;
        if buf.len() < 0x48 {
            return Err(FormatError::Invalid("Texture SNO too short".into()));
        }
        let format = TexFormat::from_raw(read_u32(buf, 0x20)?);
        let width = read_u32(buf, 0x24)?;
        let height = read_u32(buf, 0x28)?;
        let depth = read_u32(buf, 0x2c)?;
        let face_count = read_u32(buf, 0x30)?;
        let mip_hint = read_u32(buf, 0x34)? as usize;

        let mut mips = Vec::new();
        let mut mw = width.max(1);
        let mut mh = height.max(1);
        let max_entries = MAX_MIPS.min((buf.len().saturating_sub(0x38)) / 8);
        for i in 0..max_entries {
            let ser = SerData::read(buf, 0x38 + i * 8)?;
            if ser.size == 0 {
                break;
            }
            // Stop once we pass plausible mip chain (after mip 0) and mip_hint if set
            if i > 0 && mip_hint > 0 && i > mip_hint {
                break;
            }
            if ser.slice(buf).is_err() {
                break;
            }
            mips.push(TextureMipInfo {
                width: mw,
                height: mh,
                data: ser,
            });
            if mw == 1 && mh == 1 {
                break;
            }
            mw = (mw / 2).max(1);
            mh = (mh / 2).max(1);
        }
        if mips.is_empty() {
            return Err(FormatError::Invalid(format!(
                "Texture {sno_id} has no valid mip slices"
            )));
        }

        let mut frames = Vec::new();
        if buf.len() >= TEX_FRAMES_SER_OFF + 8 {
            let count_hint = read_u32(buf, TEX_FRAMES_COUNT_OFF).unwrap_or(0) as usize;
            if count_hint > 0 && count_hint <= 4096 {
                if let Ok(ser) = SerData::read(buf, TEX_FRAMES_SER_OFF) {
                    if ser.size as usize >= TEX_FRAME_STRIDE {
                        if let Ok(sub) = ser.slice(buf) {
                            let n = (sub.len() / TEX_FRAME_STRIDE).min(count_hint);
                            frames.reserve(n);
                            for ch in sub.as_chunks::<TEX_FRAME_STRIDE>().0.iter().take(n) {
                                let end = ch[..64].iter().position(|&b| b == 0).unwrap_or(64);
                                let name = String::from_utf8_lossy(&ch[..end]).into_owned();
                                let u0 = read_f32(ch, 64).unwrap_or(0.0);
                                let v0 = read_f32(ch, 68).unwrap_or(0.0);
                                let u1 = read_f32(ch, 72).unwrap_or(0.0);
                                let v1 = read_f32(ch, 76).unwrap_or(0.0);
                                if !name.is_empty()
                                    && u0.is_finite()
                                    && v0.is_finite()
                                    && u1.is_finite()
                                    && v1.is_finite()
                                    && u1 > u0
                                    && v1 > v0
                                {
                                    frames.push(TexFrame {
                                        name,
                                        u0,
                                        v0,
                                        u1,
                                        v1,
                                    });
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(Self {
            version,
            sno_id,
            format,
            width,
            height,
            depth,
            face_count,
            mips,
            frames,
        })
    }

    /// Pick the largest mip whose longest side does not exceed `max_dim` (or the smallest mip).
    pub fn pick_mip(&self, max_dim: u32) -> TextureMipInfo {
        if max_dim == 0 {
            return self.mips[0];
        }
        self.mips
            .iter()
            .copied()
            .find(|m| m.width.max(m.height) <= max_dim)
            .unwrap_or_else(|| *self.mips.last().unwrap())
    }
}

/// Decode a `Textures` SNO buffer to RGBA8, skipping mips larger than `max_dim` (and 2x2
/// box-downsampling single-mip textures that still exceed `max_dim`).
pub fn decode_texture_sno(buf: &[u8], max_dim: u32) -> Result<DecodedTexture> {
    let hdr = TextureHeader::parse(buf)?;
    let mip = hdr.pick_mip(max_dim);
    let payload = mip.data.slice(buf)?;
    let w = mip.width;
    let h = mip.height;
    let px_count = (w as usize) * (h as usize);

    let mut dec = match hdr.format {
        TexFormat::Dxt1 | TexFormat::Dxt1a => {
            let interleaved = interleave_planar_dxt1(w, h, payload)?;
            let dds = wrap_dds_fourcc(w, h, b"DXT1", &interleaved);
            let mut dec = decode_dds(&dds, w.max(h))?;
            if hdr.format == TexFormat::Dxt1 {
                dec.has_alpha = false;
            }
            dec
        }
        TexFormat::Dxt3 => {
            let interleaved = interleave_planar_dxt3(w, h, payload)?;
            let dds = wrap_dds_fourcc(w, h, b"DXT3", &interleaved);
            decode_dds(&dds, w.max(h))?
        }
        TexFormat::Dxt5 => {
            let interleaved = interleave_planar_dxt5(w, h, payload)?;
            let dds = wrap_dds_fourcc(w, h, b"DXT5", &interleaved);
            decode_dds(&dds, w.max(h))?
        }
        TexFormat::Bgra8 => {
            if payload.len() < px_count * 4 {
                return Err(FormatError::Invalid("truncated BGRA8 texture".into()));
            }
            let mut rgba = Vec::with_capacity(px_count * 4);
            let mut has_alpha = false;
            for c in payload[..px_count * 4].as_chunks::<4>().0 {
                if c[3] < 250 {
                    has_alpha = true;
                }
                rgba.extend_from_slice(&[c[2], c[1], c[0], c[3]]);
            }
            DecodedTexture {
                width: w,
                height: h,
                has_alpha,
                rgba,
            }
        }
        TexFormat::Bgr565 => {
            if payload.len() < px_count * 2 {
                return Err(FormatError::Invalid("truncated 16-bit texture".into()));
            }
            let mut rgba = Vec::with_capacity(px_count * 4);
            for c in payload[..px_count * 2].as_chunks::<2>().0 {
                let v = u16::from_le_bytes([c[0], c[1]]);
                let r = (((v >> 11) & 0x1F) * 255 / 31) as u8;
                let g = (((v >> 5) & 0x3F) * 255 / 63) as u8;
                let b = ((v & 0x1F) * 255 / 31) as u8;
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
            DecodedTexture {
                width: w,
                height: h,
                has_alpha: false,
                rgba,
            }
        }
        TexFormat::A8 => {
            if payload.len() < px_count {
                return Err(FormatError::Invalid("truncated A8 texture".into()));
            }
            let mut rgba = Vec::with_capacity(px_count * 4);
            for &a in &payload[..px_count] {
                rgba.extend_from_slice(&[a, a, a, 255]);
            }
            DecodedTexture {
                width: w,
                height: h,
                has_alpha: false,
                rgba,
            }
        }
        TexFormat::Unsupported(raw) => {
            return Err(FormatError::Unsupported(format!(
                "unsupported texture format {raw} in SNO {}",
                hdr.sno_id
            )));
        }
    };
    // Single-mip textures (such as 2048x2048 baked autoLM lightmaps) cannot be capped by mip-skip
    // alone; halve them via 2x2 box filtering so `--max-tex` bounds VRAM deterministically.
    if max_dim > 0 {
        while dec.width > max_dim || dec.height > max_dim {
            if dec.width == 1 && dec.height == 1 {
                break;
            }
            downsample_half(&mut dec);
        }
    }
    Ok(dec)
}

fn downsample_half(tex: &mut DecodedTexture) {
    let sw = tex.width as usize;
    let sh = tex.height as usize;
    let dw = (sw / 2).max(1);
    let dh = (sh / 2).max(1);
    let mut out = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        let sy0 = y * 2;
        let sy1 = (sy0 + 1).min(sh - 1);
        for x in 0..dw {
            let sx0 = x * 2;
            let sx1 = (sx0 + 1).min(sw - 1);
            let i00 = (sy0 * sw + sx0) * 4;
            let i10 = (sy0 * sw + sx1) * 4;
            let i01 = (sy1 * sw + sx0) * 4;
            let i11 = (sy1 * sw + sx1) * 4;
            let di = (y * dw + x) * 4;
            for c in 0..4 {
                let sum = tex.rgba[i00 + c] as u16
                    + tex.rgba[i10 + c] as u16
                    + tex.rgba[i01 + c] as u16
                    + tex.rgba[i11 + c] as u16;
                out[di + c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    tex.width = dw as u32;
    tex.height = dh as u32;
    tex.rgba = out;
}

fn block_count(w: u32, h: u32) -> usize {
    let bw = (w.max(1) as usize).div_ceil(4);
    let bh = (h.max(1) as usize).div_ceil(4);
    bw * bh
}

/// D3 stores DXT1/DXT1a blocks in two planes: `[colors: 4*N][indices: 4*N]`.
fn interleave_planar_dxt1(w: u32, h: u32, payload: &[u8]) -> Result<Vec<u8>> {
    let n = block_count(w, h);
    if payload.len() < n * 8 {
        return Err(FormatError::Invalid(format!(
            "truncated DXT1 mip {w}x{h}: {} < {}",
            payload.len(),
            n * 8
        )));
    }
    let colors = &payload[0..n * 4];
    let indices = &payload[n * 4..n * 8];
    let mut out = vec![0u8; n * 8];
    for i in 0..n {
        let d = i * 8;
        out[d..d + 4].copy_from_slice(&colors[i * 4..i * 4 + 4]);
        out[d + 4..d + 8].copy_from_slice(&indices[i * 4..i * 4 + 4]);
    }
    Ok(out)
}

/// D3 stores DXT3 blocks in three planes: `[alpha: 8*N][colors: 4*N][indices: 4*N]`.
fn interleave_planar_dxt3(w: u32, h: u32, payload: &[u8]) -> Result<Vec<u8>> {
    let n = block_count(w, h);
    if payload.len() < n * 16 {
        return Err(FormatError::Invalid(format!(
            "truncated DXT3 mip {w}x{h}: {} < {}",
            payload.len(),
            n * 16
        )));
    }
    let alpha = &payload[0..n * 8];
    let colors = &payload[n * 8..n * 12];
    let indices = &payload[n * 12..n * 16];
    let mut out = vec![0u8; n * 16];
    for i in 0..n {
        let d = i * 16;
        out[d..d + 8].copy_from_slice(&alpha[i * 8..i * 8 + 8]);
        out[d + 8..d + 12].copy_from_slice(&colors[i * 4..i * 4 + 4]);
        out[d + 12..d + 16].copy_from_slice(&indices[i * 4..i * 4 + 4]);
    }
    Ok(out)
}

/// D3 stores DXT5 blocks in four planes: `[a_endpoints: 2*N][a_indices: 6*N][colors: 4*N][c_indices: 4*N]`.
fn interleave_planar_dxt5(w: u32, h: u32, payload: &[u8]) -> Result<Vec<u8>> {
    let n = block_count(w, h);
    if payload.len() < n * 16 {
        return Err(FormatError::Invalid(format!(
            "truncated DXT5 mip {w}x{h}: {} < {}",
            payload.len(),
            n * 16
        )));
    }
    let a_ep = &payload[0..n * 2];
    let a_idx = &payload[n * 2..n * 8];
    let colors = &payload[n * 8..n * 12];
    let c_idx = &payload[n * 12..n * 16];
    let mut out = vec![0u8; n * 16];
    for i in 0..n {
        let d = i * 16;
        out[d..d + 2].copy_from_slice(&a_ep[i * 2..i * 2 + 2]);
        out[d + 2..d + 8].copy_from_slice(&a_idx[i * 6..i * 6 + 6]);
        out[d + 8..d + 12].copy_from_slice(&colors[i * 4..i * 4 + 4]);
        out[d + 12..d + 16].copy_from_slice(&c_idx[i * 4..i * 4 + 4]);
    }
    Ok(out)
}

fn wrap_dds_fourcc(w: u32, h: u32, fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut dds = vec![0u8; 128 + payload.len()];
    dds[0..4].copy_from_slice(b"DDS ");
    dds[4..8].copy_from_slice(&124u32.to_le_bytes()); // dwSize
    dds[8..12].copy_from_slice(&0x0008_1007u32.to_le_bytes()); // CAPS|HEIGHT|WIDTH|PIXELFORMAT|LINEARSIZE
    dds[12..16].copy_from_slice(&h.to_le_bytes());
    dds[16..20].copy_from_slice(&w.to_le_bytes());
    dds[20..24].copy_from_slice(&(payload.len() as u32).to_le_bytes());
    dds[28..32].copy_from_slice(&1u32.to_le_bytes()); // mipMapCount
    dds[76..80].copy_from_slice(&32u32.to_le_bytes()); // ddspf.dwSize
    dds[80..84].copy_from_slice(&0x4u32.to_le_bytes()); // DDPF_FOURCC
    dds[84..88].copy_from_slice(fourcc);
    dds[108..112].copy_from_slice(&0x1000u32.to_le_bytes()); // DDSCAPS_TEXTURE
    dds[128..].copy_from_slice(payload);
    dds
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SNO_MAGIC;

    #[test]
    fn decodes_synthetic_bgra8_texture() {
        let mut buf = vec![0u8; 0x100 + 16];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_TEXTURE_VERSION.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&99i32.to_le_bytes());
        buf[0x20..0x24].copy_from_slice(&0u32.to_le_bytes()); // Bgra8
        buf[0x24..0x28].copy_from_slice(&2u32.to_le_bytes());
        buf[0x28..0x2c].copy_from_slice(&2u32.to_le_bytes());
        buf[0x2c..0x30].copy_from_slice(&1u32.to_le_bytes());
        buf[0x34..0x38].copy_from_slice(&1u32.to_le_bytes());
        buf[0x38..0x3c].copy_from_slice(&0xF0u32.to_le_bytes()); // file off 0x100
        buf[0x3c..0x40].copy_from_slice(&16u32.to_le_bytes());
        // Pixel 0: B=10, G=20, R=30, A=255
        buf[0x100..0x104].copy_from_slice(&[10, 20, 30, 255]);
        let dec = decode_texture_sno(&buf, 256).unwrap();
        assert_eq!((dec.width, dec.height), (2, 2));
        assert_eq!(&dec.rgba[0..4], &[30, 20, 10, 255]);
    }

    #[test]
    fn interleaves_planar_dxt1_and_dxt5() {
        // 2 blocks (8x4): colors [A0..A3, B0..B3], indices [a0..a3, b0..b3]
        let p1 = [1, 2, 3, 4, 5, 6, 7, 8, 11, 12, 13, 14, 15, 16, 17, 18];
        let i1 = interleave_planar_dxt1(8, 4, &p1).unwrap();
        assert_eq!(i1, [1, 2, 3, 4, 11, 12, 13, 14, 5, 6, 7, 8, 15, 16, 17, 18]);

        // 2 blocks (8x4) DXT5: 4 bytes a_ep + 12 bytes a_idx + 8 bytes colors + 8 bytes c_idx
        let mut p5 = vec![0u8; 32];
        p5[0..4].copy_from_slice(&[1, 2, 3, 4]);
        p5[4..16].copy_from_slice(&[10, 11, 12, 13, 14, 15, 20, 21, 22, 23, 24, 25]);
        p5[16..24].copy_from_slice(&[30, 31, 32, 33, 40, 41, 42, 43]);
        p5[24..32].copy_from_slice(&[50, 51, 52, 53, 60, 61, 62, 63]);
        let i5 = interleave_planar_dxt5(8, 4, &p5).unwrap();
        assert_eq!(
            &i5[0..16],
            &[1, 2, 10, 11, 12, 13, 14, 15, 30, 31, 32, 33, 50, 51, 52, 53]
        );
        assert_eq!(
            &i5[16..32],
            &[3, 4, 20, 21, 22, 23, 24, 25, 40, 41, 42, 43, 60, 61, 62, 63]
        );
    }

    #[test]
    fn downsamples_single_mip_when_exceeding_max_dim() {
        let mut buf = vec![0u8; 0x100 + 16];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_TEXTURE_VERSION.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&100i32.to_le_bytes());
        buf[0x20..0x24].copy_from_slice(&0u32.to_le_bytes()); // Bgra8
        buf[0x24..0x28].copy_from_slice(&2u32.to_le_bytes());
        buf[0x28..0x2c].copy_from_slice(&2u32.to_le_bytes());
        buf[0x2c..0x30].copy_from_slice(&1u32.to_le_bytes());
        buf[0x34..0x38].copy_from_slice(&1u32.to_le_bytes());
        buf[0x38..0x3c].copy_from_slice(&0xF0u32.to_le_bytes());
        buf[0x3c..0x40].copy_from_slice(&16u32.to_le_bytes());
        // Four pixels (BGRA): R=0, 100, 100, 200 -> avg R=100; A=255
        buf[0x100..0x104].copy_from_slice(&[0, 0, 0, 255]);
        buf[0x104..0x108].copy_from_slice(&[0, 40, 100, 255]);
        buf[0x108..0x10c].copy_from_slice(&[0, 40, 100, 255]);
        buf[0x10c..0x110].copy_from_slice(&[0, 80, 200, 255]);
        let dec = decode_texture_sno(&buf, 1).unwrap();
        assert_eq!((dec.width, dec.height), (1, 1));
        assert_eq!(dec.rgba, [100, 40, 0, 255]);
    }

    #[test]
    fn parses_texture_frames() {
        let mut buf = vec![0u8; 0x300];
        buf[0..4].copy_from_slice(&SNO_MAGIC.to_le_bytes());
        buf[4..8].copy_from_slice(&EXPECTED_TEXTURE_VERSION.to_le_bytes());
        buf[0x10..0x14].copy_from_slice(&237365i32.to_le_bytes());
        buf[0x20..0x24].copy_from_slice(&0u32.to_le_bytes());
        buf[0x24..0x28].copy_from_slice(&2u32.to_le_bytes());
        buf[0x28..0x2c].copy_from_slice(&2u32.to_le_bytes());
        buf[0x2c..0x30].copy_from_slice(&1u32.to_le_bytes());
        buf[0x34..0x38].copy_from_slice(&1u32.to_le_bytes());
        buf[0x38..0x3c].copy_from_slice(&0x240u32.to_le_bytes());
        buf[0x3c..0x40].copy_from_slice(&16u32.to_le_bytes());
        // TexFrames at 0x218 (count=1) & 0x21c (offset=0x260 -> file 0x270, size=80)
        buf[0x218..0x21c].copy_from_slice(&1u32.to_le_bytes());
        buf[0x21c..0x220].copy_from_slice(&0x260u32.to_le_bytes());
        buf[0x220..0x224].copy_from_slice(&80u32.to_le_bytes());
        let f = 0x270usize;
        buf[f..f + 22].copy_from_slice(b"Barbarian_Cleave_Round");
        buf[f + 64..f + 68].copy_from_slice(&0.125f32.to_le_bytes());
        buf[f + 68..f + 72].copy_from_slice(&0.25f32.to_le_bytes());
        buf[f + 72..f + 76].copy_from_slice(&0.25f32.to_le_bytes());
        buf[f + 76..f + 80].copy_from_slice(&0.75f32.to_le_bytes());

        let hdr = TextureHeader::parse(&buf).unwrap();
        assert_eq!(hdr.frames.len(), 1);
        assert_eq!(hdr.frames[0].name, "Barbarian_Cleave_Round");
        assert!((hdr.frames[0].u0 - 0.125).abs() < 1e-5);
        assert!((hdr.frames[0].v1 - 0.75).abs() < 1e-5);
    }
}
