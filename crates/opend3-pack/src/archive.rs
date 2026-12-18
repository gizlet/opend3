//! Indexed binary archive `world.od3pak` (`b"OD3PAK1\0"`, version 1) storing packed
//! playable areas, NavMesh tiles, prop placements, and O(1) seekable `PackedAppearance` blobs.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use game_kit_pack::binio::{BinReader, BinWriter};
use game_kit_pack::texpack::TexPackSpec;
use game_kit_pack::{Aabb, PackError, Result};
use opend3_formats::appearance::AlphaMode;
use opend3_formats::scene::NavGridSquare;

use crate::mesh::{PackedAppearance, PackedSkin, PackedSubMesh, PackedVertex};

pub const PACK_FORMAT_VERSION: u32 = 1;
pub const PACK_DIR_NAME: &str = ".opend3";
pub const PACK_MANIFEST_FILE: &str = "pack.json";
pub const PACK_TEXTURES_FILE: &str = "textures.od3tex";
pub const PACK_WORLD_FILE: &str = "world.od3pak";

pub const OD3TEX_SPEC: TexPackSpec = TexPackSpec {
    magic: *b"OD3TEX1\0",
    write_version: PACK_FORMAT_VERSION,
    min_read_version: PACK_FORMAT_VERSION,
    max_read_version: PACK_FORMAT_VERSION,
};

const OD3PAK_MAGIC: [u8; 8] = *b"OD3PAK1\0";
const HEADER_SIZE: usize = 32;

#[derive(Clone, Debug)]
pub struct PackedTile {
    pub origin_x: f32,
    pub origin_y: f32,
    pub app_sno: i32,
    pub squares_x: u16,
    pub squares_y: u16,
    pub squares: Vec<NavGridSquare>,
}

#[derive(Clone, Copy, Debug)]
pub struct PackedProp {
    pub app_sno: i32,
    pub quat_xyzw: [f32; 4],
    pub pos: [f32; 3],
    pub scale: f32,
    pub has_shadow: bool,
}

#[derive(Clone, Debug)]
pub struct PackedArea {
    pub id: String,
    pub title: String,
    pub clear_rgba: [f32; 4],
    pub spawn_hint: Option<[f32; 2]>,
    pub default_yaw: f32,
    pub default_pitch: f32,
    pub default_dist: f32,
    pub tiles: Vec<PackedTile>,
    pub props: Vec<PackedProp>,
}

pub fn write_world_pack<P: AsRef<Path>>(
    path: P,
    areas: &[PackedArea],
    hero_app_sno: i32,
    appearances: &[PackedAppearance],
) -> Result<u64> {
    if let Some(parent) = path.as_ref().parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut file = File::create(path.as_ref())?;
    file.write_all(&[0u8; HEADER_SIZE])?;
    let mut cur_offset = HEADER_SIZE as u64;

    let mut sorted_apps: Vec<&PackedAppearance> = appearances.iter().collect();
    sorted_apps.sort_by_key(|a| a.sno_id);
    sorted_apps.dedup_by_key(|a| a.sno_id);

    let mut index = BinWriter::with_capacity(sorted_apps.len() * 16 + 4096);
    index.write_i32(hero_app_sno);
    index.write_u32(sorted_apps.len() as u32);
    for app in &sorted_apps {
        let blob = encode_appearance(app);
        let pad = ((8 - (cur_offset % 8)) % 8) as usize;
        if pad > 0 {
            file.write_all(&[0u8; 8][..pad])?;
            cur_offset += pad as u64;
        }
        let byte_len = u32::try_from(blob.len()).map_err(|_| {
            PackError::InvalidData(format!("appearance {} exceeds 4 GiB", app.sno_id))
        })?;
        file.write_all(&blob)?;
        index.write_i32(app.sno_id);
        index.write_u64(cur_offset);
        index.write_u32(byte_len);
        cur_offset += byte_len as u64;
    }

    index.write_u32(areas.len() as u32);
    for area in areas {
        encode_area(&mut index, area);
    }

    let table_offset = cur_offset;
    let table_bytes = index.into_bytes();
    file.write_all(&table_bytes)?;
    cur_offset += table_bytes.len() as u64;

    let mut hdr = BinWriter::with_capacity(HEADER_SIZE);
    hdr.write_bytes(&OD3PAK_MAGIC);
    hdr.write_u32(PACK_FORMAT_VERSION);
    hdr.write_u32(sorted_apps.len() as u32);
    hdr.write_u64(table_offset);
    hdr.write_u64(table_bytes.len() as u64);
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))?;
    file.write_all(hdr.as_bytes())?;
    file.flush()?;
    Ok(cur_offset)
}

pub struct WorldPack {
    file: File,
    #[cfg(not(unix))]
    lock: std::sync::Mutex<()>,
    hero_app_sno: i32,
    app_index: HashMap<i32, (u64, u32)>,
    areas: Vec<PackedArea>,
}

impl WorldPack {
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let file = File::open(path.as_ref())?;
        let file_len = file.metadata()?.len();
        if file_len < HEADER_SIZE as u64 {
            return Err(PackError::InvalidData("truncated world pack header".into()));
        }
        let mut hdr = [0u8; HEADER_SIZE];
        read_at(&file, 0, &mut hdr)?;
        let mut hr = BinReader::new(&hdr);
        if hr.read_array::<8>()? != OD3PAK_MAGIC {
            return Err(PackError::InvalidData("bad world pack magic".into()));
        }
        let version = hr.read_u32()?;
        if version != PACK_FORMAT_VERSION {
            return Err(PackError::Unsupported(format!(
                "unsupported world pack version {version}"
            )));
        }
        let _app_count = hr.read_u32()?;
        let table_offset = hr.read_u64()?;
        let table_len = hr.read_u64()?;
        if table_offset < HEADER_SIZE as u64 || table_offset + table_len > file_len {
            return Err(PackError::InvalidData(
                "world pack table out of bounds".into(),
            ));
        }
        let mut table_buf = vec![0u8; table_len as usize];
        read_at(&file, table_offset, &mut table_buf)?;
        let mut tr = BinReader::new(&table_buf);
        let hero_app_sno = tr.read_i32()?;
        let n_apps = tr.read_u32()? as usize;
        let mut app_index = HashMap::with_capacity(n_apps);
        for _ in 0..n_apps {
            let sno_id = tr.read_i32()?;
            let off = tr.read_u64()?;
            let len = tr.read_u32()?;
            if off < HEADER_SIZE as u64 || off + (len as u64) > table_offset {
                return Err(PackError::InvalidData(format!(
                    "appearance {sno_id} out of bounds"
                )));
            }
            app_index.insert(sno_id, (off, len));
        }
        let n_areas = tr.read_u32()? as usize;
        let mut areas = Vec::with_capacity(n_areas);
        for _ in 0..n_areas {
            areas.push(decode_area(&mut tr)?);
        }
        Ok(Self {
            file,
            #[cfg(not(unix))]
            lock: std::sync::Mutex::new(()),
            hero_app_sno,
            app_index,
            areas,
        })
    }

    pub fn hero_app_sno(&self) -> i32 {
        self.hero_app_sno
    }

    pub fn appearance_count(&self) -> usize {
        self.app_index.len()
    }

    pub fn areas(&self) -> &[PackedArea] {
        &self.areas
    }

    pub fn area(&self, name: &str) -> Option<&PackedArea> {
        let canonical = match name {
            "newtristram" => "tristram",
            "cainshouse" => "cain",
            "cath" => "cathedral",
            other => other,
        };
        self.areas
            .iter()
            .find(|a| a.id.eq_ignore_ascii_case(canonical))
    }

    pub fn read_appearance(&self, sno_id: i32) -> Result<PackedAppearance> {
        let &(off, len) = self
            .app_index
            .get(&sno_id)
            .ok_or_else(|| PackError::NotFound(format!("appearance {sno_id} not in world pack")))?;
        let mut buf = vec![0u8; len as usize];
        #[cfg(not(unix))]
        let _guard = self.lock.lock().unwrap();
        read_at(&self.file, off, &mut buf)?;
        decode_appearance(&buf)
    }
}

fn encode_area(w: &mut BinWriter, a: &PackedArea) {
    w.write_str(&a.id);
    w.write_str(&a.title);
    for c in a.clear_rgba {
        w.write_f32(c);
    }
    match a.spawn_hint {
        Some([x, y]) => {
            w.write_u8(1);
            w.write_f32(x);
            w.write_f32(y);
        }
        None => w.write_u8(0),
    }
    w.write_f32(a.default_yaw);
    w.write_f32(a.default_pitch);
    w.write_f32(a.default_dist);
    w.write_u32(a.tiles.len() as u32);
    for t in &a.tiles {
        w.write_f32(t.origin_x);
        w.write_f32(t.origin_y);
        w.write_i32(t.app_sno);
        w.write_u16(t.squares_x);
        w.write_u16(t.squares_y);
        w.write_u32(t.squares.len() as u32);
        for sq in &t.squares {
            w.write_f32(sq.height);
            w.write_u16(sq.flags);
        }
    }
    w.write_u32(a.props.len() as u32);
    for p in &a.props {
        w.write_i32(p.app_sno);
        for q in p.quat_xyzw {
            w.write_f32(q);
        }
        for c in p.pos {
            w.write_f32(c);
        }
        w.write_f32(p.scale);
        w.write_bool(p.has_shadow);
    }
}

fn decode_area(r: &mut BinReader<'_>) -> Result<PackedArea> {
    let id = r.read_str()?;
    let title = r.read_str()?;
    let clear_rgba = [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?];
    let spawn_hint = if r.read_u8()? != 0 {
        Some([r.read_f32()?, r.read_f32()?])
    } else {
        None
    };
    let default_yaw = r.read_f32()?;
    let default_pitch = r.read_f32()?;
    let default_dist = r.read_f32()?;
    let n_tiles = r.read_u32()? as usize;
    let mut tiles = Vec::with_capacity(n_tiles);
    for _ in 0..n_tiles {
        let origin_x = r.read_f32()?;
        let origin_y = r.read_f32()?;
        let app_sno = r.read_i32()?;
        let squares_x = r.read_u16()?;
        let squares_y = r.read_u16()?;
        let n_sq = r.read_u32()? as usize;
        let mut squares = Vec::with_capacity(n_sq);
        for _ in 0..n_sq {
            squares.push(NavGridSquare {
                height: r.read_f32()?,
                flags: r.read_u16()?,
            });
        }
        tiles.push(PackedTile {
            origin_x,
            origin_y,
            app_sno,
            squares_x,
            squares_y,
            squares,
        });
    }
    let n_props = r.read_u32()? as usize;
    let mut props = Vec::with_capacity(n_props);
    for _ in 0..n_props {
        let app_sno = r.read_i32()?;
        let quat_xyzw = [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?];
        let pos = [r.read_f32()?, r.read_f32()?, r.read_f32()?];
        let scale = r.read_f32()?;
        let has_shadow = r.read_bool()?;
        props.push(PackedProp {
            app_sno,
            quat_xyzw,
            pos,
            scale,
            has_shadow,
        });
    }
    Ok(PackedArea {
        id,
        title,
        clear_rgba,
        spawn_hint,
        default_yaw,
        default_pitch,
        default_dist,
        tiles,
        props,
    })
}

fn encode_appearance(app: &PackedAppearance) -> Vec<u8> {
    let mut w = BinWriter::with_capacity(4096);
    w.write_i32(app.sno_id);
    for c in app.bounds.min {
        w.write_f32(c);
    }
    for c in app.bounds.max {
        w.write_f32(c);
    }
    w.write_u32(app.submeshes.len() as u32);
    for sm in &app.submeshes {
        w.write_u8(sm.alpha_mode.to_u8());
        w.write_bool(sm.clamp_diffuse);
        w.write_opt_str(sm.diffuse_key.as_deref());
        w.write_opt_str(sm.lightmap_key.as_deref());
        for c in sm.bounds.min {
            w.write_f32(c);
        }
        for c in sm.bounds.max {
            w.write_f32(c);
        }
        let has_skin = sm.skin.len() == sm.vertices.len() && !sm.skin.is_empty();
        w.write_bool(has_skin);
        w.write_u32(sm.vertices.len() as u32);
        for v in &sm.vertices {
            for c in v.pos {
                w.write_f32(c);
            }
            for c in v.normal {
                w.write_f32(c);
            }
            w.write_f32(v.uv0[0]);
            w.write_f32(v.uv0[1]);
            w.write_f32(v.uv1[0]);
            w.write_f32(v.uv1[1]);
        }
        if has_skin {
            for s in &sm.skin {
                w.write_bytes(&s.bone_idx);
                w.write_bytes(&s.weight);
            }
        }
        w.write_u32(sm.indices.len() as u32);
        for &idx in &sm.indices {
            w.write_u16(idx);
        }
    }
    w.into_bytes()
}

fn decode_appearance(buf: &[u8]) -> Result<PackedAppearance> {
    let mut r = BinReader::new(buf);
    let sno_id = r.read_i32()?;
    let bounds = Aabb {
        min: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
        max: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
    };
    let n_sub = r.read_u32()? as usize;
    let mut submeshes = Vec::with_capacity(n_sub);
    for _ in 0..n_sub {
        let am_raw = r.read_u8()?;
        let alpha_mode = AlphaMode::from_u8(am_raw)
            .ok_or_else(|| PackError::InvalidData(format!("invalid alpha_mode {am_raw}")))?;
        let clamp_diffuse = r.read_bool()?;
        let diffuse_key = r.read_opt_str()?;
        let lightmap_key = r.read_opt_str()?;
        let sb = Aabb {
            min: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
            max: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
        };
        let has_skin = r.read_bool()?;
        let nv = r.read_u32()? as usize;
        let mut vertices = Vec::with_capacity(nv);
        for _ in 0..nv {
            vertices.push(PackedVertex {
                pos: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
                normal: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
                uv0: [r.read_f32()?, r.read_f32()?],
                uv1: [r.read_f32()?, r.read_f32()?],
            });
        }
        let mut skin = Vec::new();
        if has_skin {
            skin.reserve(nv);
            for _ in 0..nv {
                let bone_idx = r.read_array::<3>()?;
                let weight = r.read_array::<3>()?;
                skin.push(PackedSkin { bone_idx, weight });
            }
        }
        let ni = r.read_u32()? as usize;
        let mut indices = Vec::with_capacity(ni);
        for _ in 0..ni {
            indices.push(r.read_u16()?);
        }
        submeshes.push(PackedSubMesh {
            alpha_mode,
            clamp_diffuse,
            diffuse_key,
            lightmap_key,
            bounds: sb,
            vertices,
            skin,
            indices,
        });
    }
    Ok(PackedAppearance {
        sno_id,
        bounds,
        submeshes,
    })
}

#[cfg(unix)]
fn read_at(file: &File, mut offset: u64, mut buf: &mut [u8]) -> std::io::Result<()> {
    use std::os::unix::fs::FileExt;
    while !buf.is_empty() {
        let n = file.read_at(buf, offset)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "unexpected EOF in world pack",
            ));
        }
        offset += n as u64;
        buf = &mut buf[n..];
    }
    Ok(())
}

#[cfg(not(unix))]
fn read_at(mut file: &File, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn world_pack_roundtrip() {
        let dir = std::env::temp_dir().join(format!("opend3_pack_test_{}", std::process::id()));
        let path = dir.join("world.od3pak");
        let app = PackedAppearance {
            sno_id: 42,
            bounds: Aabb {
                min: [0.0, 0.0, 0.0],
                max: [1.0, 2.0, 3.0],
            },
            submeshes: vec![PackedSubMesh {
                alpha_mode: AlphaMode::AlphaTest,
                clamp_diffuse: true,
                diffuse_key: Some("floor/abcd".into()),
                lightmap_key: Some("lm/99".into()),
                bounds: Aabb {
                    min: [0.0, 0.0, 0.0],
                    max: [1.0, 2.0, 3.0],
                },
                vertices: vec![PackedVertex {
                    pos: [0.0, 1.0, 2.0],
                    normal: [0.0, 0.0, 1.0],
                    uv0: [0.25, 0.5],
                    uv1: [0.1, 0.2],
                }],
                skin: vec![PackedSkin {
                    bone_idx: [1, 2, 0],
                    weight: [200, 55, 0],
                }],
                indices: vec![0, 0, 0],
            }],
        };
        let area = PackedArea {
            id: "cain".into(),
            title: "凯恩的房子".into(),
            clear_rgba: [0.1, 0.2, 0.3, 1.0],
            spawn_hint: Some([10.0, 20.0]),
            default_yaw: 45.0,
            default_pitch: 48.0,
            default_dist: 50.0,
            tiles: vec![PackedTile {
                origin_x: 0.0,
                origin_y: 0.0,
                app_sno: 42,
                squares_x: 1,
                squares_y: 1,
                squares: vec![NavGridSquare {
                    height: 1.5,
                    flags: 1,
                }],
            }],
            props: vec![PackedProp {
                app_sno: 42,
                quat_xyzw: [0.0, 0.0, 0.0, 1.0],
                pos: [1.0, 2.0, 3.0],
                scale: 1.25,
                has_shadow: true,
            }],
        };

        let bytes = write_world_pack(&path, &[area], 42, &[app]).unwrap();
        assert!(bytes > HEADER_SIZE as u64);

        let pack = WorldPack::open(&path).unwrap();
        assert_eq!(pack.hero_app_sno(), 42);
        assert_eq!(pack.appearance_count(), 1);
        let got_area = pack.area("cainshouse").unwrap();
        assert_eq!(got_area.title, "凯恩的房子");
        assert_eq!(got_area.tiles[0].squares[0].height, 1.5);
        assert_eq!(got_area.props[0].scale, 1.25);

        let got_app = pack.read_appearance(42).unwrap();
        assert_eq!(got_app.submeshes[0].alpha_mode, AlphaMode::AlphaTest);
        assert!(got_app.submeshes[0].clamp_diffuse);
        assert_eq!(got_app.submeshes[0].skin[0].weight, [200, 55, 0]);
        let _ = fs::remove_dir_all(&dir);
    }
}
