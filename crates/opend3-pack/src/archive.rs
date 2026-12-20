//! Indexed binary archive `world.od3pak` (`b"OD3PAK1\0"`, version 5) storing packed
//! playable areas, NavMesh tiles, prop placements, monster archetypes, O(1) seekable
//! `PackedAppearance` blobs (including skeletons), and pre-baked `PackedAnimClip` blobs.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use game_kit_pack::binio::{BinReader, BinWriter};
use game_kit_pack::texpack::TexPackSpec;
use game_kit_pack::{Aabb, PackError, Result};
use opend3_formats::appearance::AlphaMode;
use opend3_formats::scene::NavGridSquare;

use crate::anim::{PackedAnimClip, PackedBone, PackedBoneTrack, ANIM_SLOT_COUNT};
use crate::mesh::{PackedAppearance, PackedSkin, PackedSubMesh, PackedVertex};

/// V5 gives each area an independent compressed payload. V3 and v4 embedded
/// every NavMesh and prop list in the index and are still readable.
pub const PACK_FORMAT_VERSION: u32 = 5;
const MAX_AREA_BYTES: usize = 64 * 1024 * 1024;
pub const PACK_MIN_READ_VERSION: u32 = 3;
pub const PACK_DIR_NAME: &str = ".opend3";
pub const PACK_MANIFEST_FILE: &str = "pack.json";
pub const PACK_TEXTURES_FILE: &str = "textures.od3tex";
pub const PACK_WORLD_FILE: &str = "world.od3pak";
pub const PACK_CATALOG_FILE: &str = "catalog.od3cat";
pub const PACK_AUDIO_FILE: &str = "audio.od3aud";

pub const OD3TEX_SPEC: TexPackSpec = TexPackSpec {
    magic: *b"OD3TEX1\0",
    write_version: 1,
    min_read_version: 1,
    max_read_version: 1,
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
    pub idle_anim_sno: i32,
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

#[derive(Clone, Debug)]
pub struct PackedMonsterArchetype {
    pub id: String,
    pub name: String,
    pub app_sno: i32,
    pub weapon_app_sno: i32,
    pub anims: [i32; ANIM_SLOT_COUNT],
    pub max_hp: f32,
    pub damage: f32,
    pub move_speed: f32,
    pub radius: f32,
    pub aggro_range: f32,
    pub attack_range: f32,
    pub xp: u32,
}

pub struct WorldPackInput<'a> {
    pub areas: &'a [PackedArea],
    pub hero_app_sno: i32,
    pub hero_weapon_app_sno: i32,
    pub hero_anims: [i32; ANIM_SLOT_COUNT],
    pub monsters: &'a [PackedMonsterArchetype],
    pub appearances: &'a [PackedAppearance],
    pub clips: &'a [PackedAnimClip],
}

pub fn write_world_pack<P: AsRef<Path>>(path: P, input: &WorldPackInput<'_>) -> Result<u64> {
    if let Some(parent) = path.as_ref().parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let mut file = File::create(path.as_ref())?;
    file.write_all(&[0u8; HEADER_SIZE])?;
    let mut cur_offset = HEADER_SIZE as u64;

    let mut sorted_apps: Vec<&PackedAppearance> = input.appearances.iter().collect();
    sorted_apps.sort_by_key(|a| a.sno_id);
    sorted_apps.dedup_by_key(|a| a.sno_id);

    let mut sorted_clips: Vec<&PackedAnimClip> = input.clips.iter().collect();
    sorted_clips.sort_by_key(|c| (c.app_sno, c.anim_sno));
    sorted_clips.dedup_by_key(|c| (c.app_sno, c.anim_sno));

    let mut index =
        BinWriter::with_capacity(sorted_apps.len() * 16 + sorted_clips.len() * 20 + 4096);
    index.write_i32(input.hero_app_sno);
    index.write_i32(input.hero_weapon_app_sno);
    for a in input.hero_anims {
        index.write_i32(a);
    }

    index.write_u32(sorted_apps.len() as u32);
    for app in &sorted_apps {
        let raw_blob = encode_appearance(app);
        let blob = zlib_compress(&raw_blob)?;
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

    index.write_u32(sorted_clips.len() as u32);
    for clip in &sorted_clips {
        let raw_blob = encode_clip(clip);
        let blob = zlib_compress(&raw_blob)?;
        let pad = ((8 - (cur_offset % 8)) % 8) as usize;
        if pad > 0 {
            file.write_all(&[0u8; 8][..pad])?;
            cur_offset += pad as u64;
        }
        let byte_len = u32::try_from(blob.len()).map_err(|_| {
            PackError::InvalidData(format!(
                "clip ({},{}) exceeds 4 GiB",
                clip.app_sno, clip.anim_sno
            ))
        })?;
        file.write_all(&blob)?;
        index.write_i32(clip.app_sno);
        index.write_i32(clip.anim_sno);
        index.write_u64(cur_offset);
        index.write_u32(byte_len);
        cur_offset += byte_len as u64;
    }

    index.write_u32(input.monsters.len() as u32);
    for m in input.monsters {
        encode_monster(&mut index, m);
    }

    index.write_u32(input.areas.len() as u32);
    let mut ids = std::collections::HashSet::new();
    for area in input.areas {
        if area.id.is_empty() || !ids.insert(area.id.to_ascii_lowercase()) {
            return Err(PackError::InvalidData(format!(
                "empty or duplicate area id {:?}",
                area.id
            )));
        }
        let mut payload = BinWriter::new();
        encode_area(&mut payload, area);
        if payload.len() > MAX_AREA_BYTES {
            return Err(PackError::InvalidData(format!(
                "area {} exceeds the streaming budget",
                area.id
            )));
        }
        let blob = zlib_compress(payload.as_bytes())?;
        index.write_str(&area.id);
        index.write_u64(cur_offset);
        index.write_u32(blob.len() as u32);
        index.write_u32(payload.len() as u32);
        file.write_all(&blob)?;
        cur_offset += blob.len() as u64;
    }

    let table_offset = cur_offset;
    let table_bytes = zlib_compress(&index.into_bytes())?;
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

enum AreaEntry {
    Embedded(Box<PackedArea>),
    OnDisk {
        offset: u64,
        size: u32,
        decoded_size: u32,
    },
}

pub struct WorldPack {
    file: File,
    #[cfg(not(unix))]
    lock: std::sync::Mutex<()>,
    compressed: bool,
    hero_app_sno: i32,
    hero_weapon_app_sno: i32,
    hero_anims: [i32; ANIM_SLOT_COUNT],
    app_index: HashMap<i32, (u64, u32)>,
    clip_index: HashMap<(i32, i32), (u64, u32)>,
    monsters: Vec<PackedMonsterArchetype>,
    areas: HashMap<String, AreaEntry>,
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
        if !(PACK_MIN_READ_VERSION..=PACK_FORMAT_VERSION).contains(&version) {
            return Err(PackError::Unsupported(format!(
                "unsupported world pack version {version} (expected {PACK_MIN_READ_VERSION}..={PACK_FORMAT_VERSION}; re-run `opend3 pack`)"
            )));
        }
        let compressed = version >= 4;
        let _app_count = hr.read_u32()?;
        let table_offset = hr.read_u64()?;
        let table_len = hr.read_u64()?;
        if table_offset < HEADER_SIZE as u64
            || table_offset > file_len
            || table_len > file_len - table_offset
        {
            return Err(PackError::InvalidData(
                "world pack table out of bounds".into(),
            ));
        }
        let mut raw_table_buf = vec![0u8; table_len as usize];
        read_at(&file, table_offset, &mut raw_table_buf)?;
        let table_buf = if compressed {
            zlib_decompress(&raw_table_buf)?
        } else {
            raw_table_buf
        };
        let mut tr = BinReader::new(&table_buf);

        let hero_app_sno = tr.read_i32()?;
        let hero_weapon_app_sno = tr.read_i32()?;
        let mut hero_anims = [-1i32; ANIM_SLOT_COUNT];
        for slot in &mut hero_anims {
            *slot = tr.read_i32()?;
        }

        let n_apps = tr.read_u32()? as usize;
        let mut app_index = HashMap::with_capacity(n_apps);
        for _ in 0..n_apps {
            let sno_id = tr.read_i32()?;
            let off = tr.read_u64()?;
            let len = tr.read_u32()?;
            if off < HEADER_SIZE as u64 || off > table_offset || u64::from(len) > table_offset - off
            {
                return Err(PackError::InvalidData(format!(
                    "appearance {sno_id} out of bounds"
                )));
            }
            app_index.insert(sno_id, (off, len));
        }

        let n_clips = tr.read_u32()? as usize;
        let mut clip_index = HashMap::with_capacity(n_clips);
        for _ in 0..n_clips {
            let app_sno = tr.read_i32()?;
            let anim_sno = tr.read_i32()?;
            let off = tr.read_u64()?;
            let len = tr.read_u32()?;
            if off < HEADER_SIZE as u64 || off > table_offset || u64::from(len) > table_offset - off
            {
                return Err(PackError::InvalidData(format!(
                    "clip ({app_sno},{anim_sno}) out of bounds"
                )));
            }
            clip_index.insert((app_sno, anim_sno), (off, len));
        }

        let n_mon = tr.read_u32()? as usize;
        let mut monsters = Vec::with_capacity(n_mon);
        for _ in 0..n_mon {
            monsters.push(decode_monster(&mut tr)?);
        }

        let n_areas = tr.read_u32()? as usize;
        let mut areas = HashMap::new();
        for _ in 0..n_areas {
            let (id, entry) = if version < 5 {
                let area = decode_area(&mut tr)?;
                (area.id.clone(), AreaEntry::Embedded(Box::new(area)))
            } else {
                let id = tr.read_str()?;
                let offset = tr.read_u64()?;
                let size = tr.read_u32()?;
                let decoded_size = tr.read_u32()?;
                if offset < HEADER_SIZE as u64
                    || offset > table_offset
                    || u64::from(size) > table_offset - offset
                    || size == 0
                    || decoded_size == 0
                    || decoded_size as usize > MAX_AREA_BYTES
                    || size as usize > MAX_AREA_BYTES * 2
                {
                    return Err(PackError::InvalidData(format!("invalid area record {id}")));
                }
                (
                    id,
                    AreaEntry::OnDisk {
                        offset,
                        size,
                        decoded_size,
                    },
                )
            };
            if id.is_empty() || areas.insert(id.to_ascii_lowercase(), entry).is_some() {
                return Err(PackError::InvalidData(format!(
                    "empty or duplicate area id {id:?}"
                )));
            }
        }

        Ok(Self {
            file,
            #[cfg(not(unix))]
            lock: std::sync::Mutex::new(()),
            compressed,
            hero_app_sno,
            hero_weapon_app_sno,
            hero_anims,
            app_index,
            clip_index,
            monsters,
            areas,
        })
    }

    pub fn hero_app_sno(&self) -> i32 {
        self.hero_app_sno
    }

    pub fn hero_weapon_app_sno(&self) -> i32 {
        self.hero_weapon_app_sno
    }

    pub fn hero_anims(&self) -> [i32; ANIM_SLOT_COUNT] {
        self.hero_anims
    }

    pub fn monsters(&self) -> &[PackedMonsterArchetype] {
        &self.monsters
    }

    pub fn appearance_count(&self) -> usize {
        self.app_index.len()
    }

    pub fn clip_count(&self) -> usize {
        self.clip_index.len()
    }

    pub fn area_count(&self) -> usize {
        self.areas.len()
    }

    /// Check for optional geometry without reading its compressed payload.
    pub fn has_area(&self, name: &str) -> bool {
        self.areas.contains_key(&name.to_ascii_lowercase())
    }

    /// Loads just the requested area or DRLG tile. The caller owns the decoded data,
    /// so dropping a zone also releases its navigation grid and props.
    pub fn read_area(&self, name: &str) -> Result<PackedArea> {
        let entry = self
            .areas
            .get(&name.to_ascii_lowercase())
            .ok_or_else(|| PackError::NotFound(format!("area `{name}` not in world pack")))?;
        match entry {
            AreaEntry::Embedded(a) => Ok((**a).clone()),
            &AreaEntry::OnDisk {
                offset,
                size,
                decoded_size,
            } => {
                let mut compressed = vec![0; size as usize];
                #[cfg(not(unix))]
                let _guard = self.lock.lock().unwrap();
                read_at(&self.file, offset, &mut compressed)?;
                let mut raw = Vec::with_capacity(decoded_size as usize);
                ZlibDecoder::new(compressed.as_slice())
                    .take(u64::from(decoded_size) + 1)
                    .read_to_end(&mut raw)?;
                if raw.len() != decoded_size as usize {
                    return Err(PackError::InvalidData(format!(
                        "area `{name}` has incorrect length"
                    )));
                }
                let mut r = BinReader::new(&raw);
                let area = decode_area(&mut r)?;
                if r.remaining() != 0 || !area.id.eq_ignore_ascii_case(name) {
                    return Err(PackError::InvalidData(format!(
                        "area index mismatch for `{name}`"
                    )));
                }
                Ok(area)
            }
        }
    }

    /// Whether appearance `sno_id` is packed.
    pub fn has_appearance(&self, sno_id: i32) -> bool {
        self.app_index.contains_key(&sno_id)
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
        if self.compressed {
            let dec = zlib_decompress(&buf)?;
            decode_appearance(&dec)
        } else {
            decode_appearance(&buf)
        }
    }

    pub fn read_clip(&self, app_sno: i32, anim_sno: i32) -> Result<PackedAnimClip> {
        let &(off, len) = self.clip_index.get(&(app_sno, anim_sno)).ok_or_else(|| {
            PackError::NotFound(format!("clip ({app_sno},{anim_sno}) not in world pack"))
        })?;
        let mut buf = vec![0u8; len as usize];
        #[cfg(not(unix))]
        let _guard = self.lock.lock().unwrap();
        read_at(&self.file, off, &mut buf)?;
        if self.compressed {
            let dec = zlib_decompress(&buf)?;
            decode_clip(&dec)
        } else {
            decode_clip(&buf)
        }
    }
}

fn zlib_compress(input: &[u8]) -> Result<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::with_capacity(input.len() / 2), Compression::fast());
    enc.write_all(input)?;
    Ok(enc.finish()?)
}

fn zlib_decompress(input: &[u8]) -> Result<Vec<u8>> {
    let mut dec = ZlibDecoder::new(input);
    let mut out = Vec::with_capacity(input.len().saturating_mul(2));
    dec.read_to_end(&mut out)?;
    Ok(out)
}

fn encode_monster(w: &mut BinWriter, m: &PackedMonsterArchetype) {
    w.write_str(&m.id);
    w.write_str(&m.name);
    w.write_i32(m.app_sno);
    w.write_i32(m.weapon_app_sno);
    for a in m.anims {
        w.write_i32(a);
    }
    w.write_f32(m.max_hp);
    w.write_f32(m.damage);
    w.write_f32(m.move_speed);
    w.write_f32(m.radius);
    w.write_f32(m.aggro_range);
    w.write_f32(m.attack_range);
    w.write_u32(m.xp);
}

fn decode_monster(r: &mut BinReader<'_>) -> Result<PackedMonsterArchetype> {
    let id = r.read_str()?;
    let name = r.read_str()?;
    let app_sno = r.read_i32()?;
    let weapon_app_sno = r.read_i32()?;
    let mut anims = [-1i32; ANIM_SLOT_COUNT];
    for a in &mut anims {
        *a = r.read_i32()?;
    }
    Ok(PackedMonsterArchetype {
        id,
        name,
        app_sno,
        weapon_app_sno,
        anims,
        max_hp: r.read_f32()?,
        damage: r.read_f32()?,
        move_speed: r.read_f32()?,
        radius: r.read_f32()?,
        aggro_range: r.read_f32()?,
        attack_range: r.read_f32()?,
        xp: r.read_u32()?,
    })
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
        w.write_i32(p.idle_anim_sno);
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
    if n_tiles > r.remaining() / 20 {
        return Err(PackError::InvalidData("invalid area tile count".into()));
    }
    let mut tiles = Vec::with_capacity(n_tiles);
    for _ in 0..n_tiles {
        let origin_x = r.read_f32()?;
        let origin_y = r.read_f32()?;
        let app_sno = r.read_i32()?;
        let squares_x = r.read_u16()?;
        let squares_y = r.read_u16()?;
        let n_sq = r.read_u32()? as usize;
        if n_sq != usize::from(squares_x) * usize::from(squares_y) || n_sq > r.remaining() / 6 {
            return Err(PackError::InvalidData(
                "invalid navigation grid size".into(),
            ));
        }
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
    if n_props > r.remaining() / 41 {
        return Err(PackError::InvalidData("invalid area prop count".into()));
    }
    let mut props = Vec::with_capacity(n_props);
    for _ in 0..n_props {
        let app_sno = r.read_i32()?;
        let quat_xyzw = [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?];
        let pos = [r.read_f32()?, r.read_f32()?, r.read_f32()?];
        let scale = r.read_f32()?;
        let has_shadow = r.read_bool()?;
        let idle_anim_sno = r.read_i32()?;
        props.push(PackedProp {
            app_sno,
            quat_xyzw,
            pos,
            scale,
            has_shadow,
            idle_anim_sno,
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
    w.write_i16(app.right_weapon_bone);
    w.write_i16(app.left_weapon_bone);
    w.write_u16(app.bones.len() as u16);
    for b in &app.bones {
        w.write_i16(b.parent);
        for c in b.inv_bind_q {
            w.write_f32(c);
        }
        for c in b.inv_bind_p {
            w.write_f32(c);
        }
        w.write_f32(b.inv_bind_s);
        for c in b.local_q {
            w.write_f32(c);
        }
        for c in b.local_p {
            w.write_f32(c);
        }
        w.write_f32(b.local_s);
    }
    w.write_u32(app.submeshes.len() as u32);
    for sm in &app.submeshes {
        w.write_u8((sm.alpha_mode.to_u8() & 0x03) | (sm.armor_tag << 2));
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
    let right_weapon_bone = r.read_i16()?;
    let left_weapon_bone = r.read_i16()?;
    let n_bones = r.read_u16()? as usize;
    let mut bones = Vec::with_capacity(n_bones);
    for _ in 0..n_bones {
        bones.push(PackedBone {
            parent: r.read_i16()?,
            inv_bind_q: [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?],
            inv_bind_p: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
            inv_bind_s: r.read_f32()?,
            local_q: [r.read_f32()?, r.read_f32()?, r.read_f32()?, r.read_f32()?],
            local_p: [r.read_f32()?, r.read_f32()?, r.read_f32()?],
            local_s: r.read_f32()?,
        });
    }
    let n_sub = r.read_u32()? as usize;
    let mut submeshes = Vec::with_capacity(n_sub);
    for _ in 0..n_sub {
        let am_raw = r.read_u8()?;
        let alpha_mode = AlphaMode::from_u8(am_raw & 0x03)
            .ok_or_else(|| PackError::InvalidData(format!("invalid alpha_mode {am_raw}")))?;
        let armor_tag = am_raw >> 2;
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
            armor_tag,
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
        bones,
        right_weapon_bone,
        left_weapon_bone,
    })
}

fn encode_clip(clip: &PackedAnimClip) -> Vec<u8> {
    let mut w = BinWriter::with_capacity(2048);
    w.write_i32(clip.app_sno);
    w.write_i32(clip.anim_sno);
    w.write_u16(clip.frame_count);
    w.write_f32(clip.fps);
    w.write_f32(clip.hit_frac);
    w.write_u16(clip.tracks.len() as u16);
    for t in &clip.tracks {
        w.write_u16(t.bone_idx);
        w.write_u16(t.trans.len() as u16);
        for v in &t.trans {
            w.write_f32(v[0]);
            w.write_f32(v[1]);
            w.write_f32(v[2]);
        }
        w.write_u16(t.rot.len() as u16);
        for q in &t.rot {
            w.write_i16(q[0]);
            w.write_i16(q[1]);
            w.write_i16(q[2]);
            w.write_i16(q[3]);
        }
        w.write_u16(t.scale.len() as u16);
        for &s in &t.scale {
            w.write_f32(s);
        }
    }
    w.into_bytes()
}

fn decode_clip(buf: &[u8]) -> Result<PackedAnimClip> {
    let mut r = BinReader::new(buf);
    let app_sno = r.read_i32()?;
    let anim_sno = r.read_i32()?;
    let frame_count = r.read_u16()?;
    let fps = r.read_f32()?;
    let hit_frac = r.read_f32()?;
    let n_tracks = r.read_u16()? as usize;
    let mut tracks = Vec::with_capacity(n_tracks);
    for _ in 0..n_tracks {
        let bone_idx = r.read_u16()?;
        let nt = r.read_u16()? as usize;
        let mut trans = Vec::with_capacity(nt);
        for _ in 0..nt {
            trans.push([r.read_f32()?, r.read_f32()?, r.read_f32()?]);
        }
        let nr = r.read_u16()? as usize;
        let mut rot = Vec::with_capacity(nr);
        for _ in 0..nr {
            rot.push([r.read_i16()?, r.read_i16()?, r.read_i16()?, r.read_i16()?]);
        }
        let ns = r.read_u16()? as usize;
        let mut scale = Vec::with_capacity(ns);
        for _ in 0..ns {
            scale.push(r.read_f32()?);
        }
        tracks.push(PackedBoneTrack {
            bone_idx,
            trans,
            rot,
            scale,
        });
    }
    Ok(PackedAnimClip {
        app_sno,
        anim_sno,
        frame_count,
        fps,
        hit_frac,
        tracks,
    })
}

#[cfg(unix)]
pub(crate) fn read_at(file: &File, mut offset: u64, mut buf: &mut [u8]) -> std::io::Result<()> {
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
pub(crate) fn read_at(mut file: &File, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom};
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_areas_from_v3_and_v4_are_still_readable() {
        let area = PackedArea {
            id: "legacy".into(),
            title: "Legacy".into(),
            clear_rgba: [0.; 4],
            spawn_hint: None,
            default_yaw: 0.,
            default_pitch: 0.,
            default_dist: 20.,
            tiles: Vec::new(),
            props: Vec::new(),
        };
        let mut index = BinWriter::new();
        for _ in 0..2 + ANIM_SLOT_COUNT {
            index.write_i32(-1);
        }
        for _ in 0..3 {
            index.write_u32(0);
        }
        index.write_u32(1);
        encode_area(&mut index, &area);
        for version in [3, 4] {
            let raw = if version == 3 {
                index.as_bytes().to_vec()
            } else {
                zlib_compress(index.as_bytes()).unwrap()
            };
            let mut bytes = BinWriter::new();
            bytes.write_bytes(&OD3PAK_MAGIC);
            bytes.write_u32(version);
            bytes.write_u32(0);
            bytes.write_u64(HEADER_SIZE as u64);
            bytes.write_u64(raw.len() as u64);
            bytes.write_bytes(&raw);
            let path =
                std::env::temp_dir().join(format!("opend3-v{version}-{}", std::process::id()));
            fs::write(&path, bytes.as_bytes()).unwrap();
            let pack = WorldPack::open(&path).unwrap();
            assert_eq!(pack.area_count(), 1);
            assert_eq!(pack.read_area("Legacy").unwrap().title, "Legacy");
            drop(pack);
            fs::remove_file(path).unwrap();
        }
    }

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
            bones: vec![PackedBone {
                parent: -1,
                inv_bind_q: [0.0, 0.0, 0.0, 1.0],
                inv_bind_p: [0.0, 0.0, -4.0],
                inv_bind_s: 1.0,
                local_q: [0.0, 0.0, 0.0, 1.0],
                local_p: [0.0, 0.0, 4.0],
                local_s: 1.0,
            }],
            right_weapon_bone: 0,
            left_weapon_bone: -1,
            submeshes: vec![PackedSubMesh {
                alpha_mode: AlphaMode::AlphaTest,
                clamp_diffuse: true,
                armor_tag: (1 << 2) | 2,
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
                    bone_idx: [0, 0, 0],
                    weight: [255, 0, 0],
                }],
                indices: vec![0, 0, 0],
            }],
        };
        let clip = PackedAnimClip {
            app_sno: 42,
            anim_sno: 7500,
            frame_count: 2,
            fps: 30.0,
            hit_frac: 0.5,
            tracks: vec![PackedBoneTrack {
                bone_idx: 0,
                trans: vec![[0.0, 0.0, 4.0]],
                rot: vec![[0, 0, 0, 32767], [0, 0, 1000, 32751]],
                scale: vec![1.0],
            }],
        };
        let monster = PackedMonsterArchetype {
            id: "zombie_a".into(),
            name: "活死人".into(),
            app_sno: 42,
            weapon_app_sno: -1,
            anims: [7500, -1, -1, -1, -1, -1, -1, -1],
            max_hp: 95.0,
            damage: 11.0,
            move_speed: 11.5,
            radius: 2.2,
            aggro_range: 46.0,
            attack_range: 7.2,
            xp: 30,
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
                idle_anim_sno: 7500,
            }],
        };

        let bytes = write_world_pack(
            &path,
            &WorldPackInput {
                areas: &[area],
                hero_app_sno: 42,
                hero_weapon_app_sno: -1,
                hero_anims: [7500, -1, -1, -1, -1, -1, -1, -1],
                monsters: &[monster],
                appearances: &[app],
                clips: &[clip],
            },
        )
        .unwrap();
        assert!(bytes > HEADER_SIZE as u64);

        let pack = WorldPack::open(&path).unwrap();
        assert_eq!(pack.hero_app_sno(), 42);
        assert_eq!(pack.appearance_count(), 1);
        assert_eq!(pack.clip_count(), 1);
        assert_eq!(pack.monsters()[0].name, "活死人");
        assert!(matches!(pack.areas["cain"], AreaEntry::OnDisk { .. }));
        assert!(pack.read_area("missing").is_err());
        let got_area = pack.read_area("CAIN").unwrap();
        assert_eq!(got_area.title, "凯恩的房子");
        assert_eq!(got_area.props[0].idle_anim_sno, 7500);

        let got_app = pack.read_appearance(42).unwrap();
        assert_eq!(got_app.bones.len(), 1);
        assert_eq!(got_app.right_weapon_bone, 0);
        assert_eq!(got_app.submeshes[0].armor_tag, (1 << 2) | 2);
        let got_clip = pack.read_clip(42, 7500).unwrap();
        assert_eq!(got_clip.frame_count, 2);
        assert_eq!(got_clip.tracks[0].rot[1][2], 1000);
        // A damaged area is reported at first use. It never blocks opening
        // the index or reading unrelated resources.
        let AreaEntry::OnDisk { offset, .. } = pack.areas["cain"] else {
            unreachable!()
        };
        let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        use std::io::{Seek, SeekFrom};
        file.seek(SeekFrom::Start(offset)).unwrap();
        file.write_all(&[0, 0, 0, 0]).unwrap();
        drop(file);
        let reopened = WorldPack::open(&path).unwrap();
        assert!(reopened.read_area("cain").is_err());
        assert!(reopened.read_appearance(42).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
}
